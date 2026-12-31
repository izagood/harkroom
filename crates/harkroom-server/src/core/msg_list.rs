//! S5.3 C1b-1b — 채널·스레드 메시지 목록 `GET /channels/{id}/messages`(TS `messageRoutes.ts` 의 같은 줄 + `listMessages`).
//!
//! - 문장은 TS 정본 `LIST_MESSAGES_SQL`·`HAS_OLDER_SQL`(`services/messages.ts`)과 `PLAN_PROGRESS_PLANS_SQL`·
//!   `CHILD_FACTS_AUDIENCE_SQL`(`services/threadPlan.ts`) 그대로 — `golden/sql_fragments.json` 에서 읽는다.
//! - 행 JSON 은 Postgres 가 만든다(`row_to_json`, 칸 순서 = 열 순서). 맨 겉 timestamptz 셋만 toISOString 꼴(`msg_read.rs` 와 같다).
//! - 머리 행(답글 아님·지우지 않음)에는 `planProgress` 를 맨 끝 키로 붙인다 — TS `attachPlanProgress` 가 객체에 키를 더하는 것과 같은 자리.
//!   진행률 계산은 `shared/planGraph.ts` 의 `derivePlan`·`planProgress` 를 옮긴 [`plan_progress`] 다(청중 기준, 자식은 1단).
//! - 순서가 규칙이다(TS 와 같다): 인증(401) → id 검사(400) → 쿼리 검사(400) → 채널을 볼 수 있는지(403, 없는 채널은 통과 → 빈 목록).
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err, json_ok};
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Map, Value};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

struct Sql {
    thread_around: String,
    thread_before: String,
    thread_since: String,
    thread_latest: String,
    around: String,
    before: String,
    before_feed: String,
    since: String,
    latest: String,
    has_older_channel: String,
    has_older_feed: String,
    has_older_thread: String,
    plans: String,
    children: String,
    visible: String,
    read_list_row: String,
    /// `message.read` 의 `turnId` 갈래 — 스레드·채널 since 문장에 「내가 그 턴에 쓴 글」 조건만 더한 것([`turn_scoped`]).
    thread_since_turn: String,
    since_turn: String,
    /// `message.read` 의 거르기 갈래(TC2+CL-7) — since 문장에 [`FILTER_COND`] 만 더한 것([`filter_scoped`]).
    thread_since_filtered: String,
    since_filtered: String,
    /// CL-9 N4 — 스레드 두 피드(`lane=human` 채팅 · `lane=work` 작업 로그). 스레드 갈래 넷과 hasMore 에 칸 조건만 더한 것([`lane_scoped`]).
    lane_human: LaneSql,
    lane_work: LaneSql,
}

/// 한 피드(칸)의 스레드 갈래 — [`Sql`] 의 `thread_*`·`has_older_thread` 와 같은 자리·같은 bind.
struct LaneSql {
    thread_around: String,
    thread_before: String,
    thread_since: String,
    thread_latest: String,
    has_older_thread: String,
    /// 작업 로그 글이 어느 일(위임·계획 단계)의 글인지 — [`WORK_OF_SQL`]. 채팅 피드는 쓰지 않는다.
    work_of: bool,
}

/// 갈래 문장을 감싼다 — 행마다 (본문 json, id, seq, 머리인가). 갈래는 모두 seq 오름차순으로 끝나므로 겉 `order by` 가 같은 순서다.
pub(crate) fn wrap(branch: &str) -> String {
    format!(
        "select (select json_object_agg(e.key, case e.key \
               when 'createdAt' then to_json({}) \
               when 'editedAt' then to_json({}) \
               when 'deletedAt' then to_json({}) \
               else e.value end order by e.ord) \
             from json_each(row_to_json(t)) with ordinality as e(key, value, ord))::text as body, \
           t.id::text as id, t.seq::int8 as seq, t.\"threadRootId\"::text as thread_root_id, \
           (t.\"threadRootId\" is null and t.\"deletedAt\" is null) as is_root \
         from ({branch}) t order by t.seq",
        crate::iso!("t.\"createdAt\""),
        crate::iso!("t.\"editedAt\""),
        crate::iso!("t.\"deletedAt\""),
    )
}

fn sql() -> &'static Sql {
    static S: OnceLock<Sql> = OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        // CL-4 — 답글 수를 사람 칸만 센다(마이그레이션 239).
        let frag = |k: &str| {
            super::chat_lane::reply_count_sql(
                v[k].as_str()
                    .unwrap_or_else(|| panic!("golden fragment {k}"))
                    .to_string(),
            )
        };
        Sql {
            thread_around: wrap(&frag("list_messages_threadAround")),
            thread_before: wrap(&frag("list_messages_threadBefore")),
            thread_since: wrap(&frag("list_messages_threadSince")),
            thread_latest: wrap(&frag("list_messages_threadLatest")),
            around: wrap(&frag("list_messages_around")),
            before: wrap(&frag("list_messages_before")),
            before_feed: wrap(&frag("list_messages_beforeFeed")),
            since: wrap(&frag("list_messages_since")),
            latest: wrap(&frag("list_messages_latest")),
            has_older_channel: frag("has_older_channel"),
            has_older_feed: frag("has_older_feed"),
            has_older_thread: frag("has_older_thread"),
            plans: format!(
                "select p.root_id::text, p.channel_id::text, p.doc::text, p.rev::int8, {} \
                 from ({}) p",
                crate::iso!("p.updated_at"),
                digest_frag(&frag("plan_progress_plans"), ", doc,")
            ),
            children: format!(
                "select f.id::text, f.channel_id::text, f.doc::text, f.public_channel from ({}) f",
                digest_frag(&frag("plan_progress_children"), " p.doc,")
            ),
            visible: format!(
                "select {} as visible from channel c where c.id = $2::uuid",
                frag("channel_visible_c_p1uuid")
            ),
            read_list_row: wrap(&frag("read_list_row")),
            thread_since_turn: wrap(&turn_scoped(
                &frag("list_messages_threadSince"),
                "m.seq > $3 and",
                "$5",
                "$6",
            )),
            since_turn: wrap(&turn_scoped(
                &frag("list_messages_since"),
                "m.seq > $2 and",
                "$4",
                "$5",
            )),
            thread_since_filtered: wrap(&filter_scoped(
                &frag("list_messages_threadSince"),
                "m.seq > $3 and",
                "$5",
            )),
            since_filtered: wrap(&filter_scoped(
                &frag("list_messages_since"),
                "m.seq > $2 and",
                "$4",
            )),
            lane_human: lane_sql(&frag, FeedLane::Chat),
            lane_work: lane_sql(&frag, FeedLane::Work),
        }
    })
}

/// CL-9 N4 — 스레드 목록의 피드 칸(`lane=`). 채팅(`human`)·작업 로그(`work`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedLane {
    /// 사람 채팅 줄기. 칸이 비어 있는 글(N2 이관 전 옛 글·TS 로 넘어간 글)도 여기 — 규칙 4 「못 정하면 채팅」(숨기지 않는 쪽).
    Chat,
    /// 작업 로그 줄기 — `lane = 'work'` 로 찍힌 글만. 글마다 어느 일의 것인지(`work`) 붙는다.
    Work,
}

impl FeedLane {
    /// 답글(머리 아님)에 거는 조건 — 머리 글은 두 피드 모두에 늘 실린다(스레드 집계·계획 진행률이 머리에 붙는다).
    fn cond(self, col: &str) -> String {
        match self {
            FeedLane::Chat => format!("coalesce({col}, 'human') = 'human' and"),
            FeedLane::Work => format!("{col} = 'work' and"),
        }
    }
}

/// 스레드 갈래에 피드 칸 조건을 더한다 — 답글을 고르는 기준 조건(`anchor`) 바로 뒤. 기준 조건이 없으면 골든 문장이 바뀐 것이니
/// 시작할 때 터뜨린다(조용히 칸 조건 없는 문장을 쓰지 않는다).
fn lane_scoped(branch: &str, anchor: &str, cond: &str) -> String {
    assert!(
        branch.contains(anchor),
        "lane_scoped: 기준 조건 `{anchor}` 이 없다"
    );
    branch.replace(anchor, &format!("{anchor} {cond}"))
}

fn lane_sql(frag: &dyn Fn(&str) -> String, lane: FeedLane) -> LaneSql {
    const REPLIES: &str = "m.channel_id = $1::uuid and m.thread_root_id = $2::uuid and";
    let m = lane.cond("m.lane");
    LaneSql {
        thread_around: wrap(&lane_scoped(
            &frag("list_messages_threadAround"),
            REPLIES,
            &m,
        )),
        thread_before: wrap(&lane_scoped(
            &frag("list_messages_threadBefore"),
            REPLIES,
            &m,
        )),
        thread_since: wrap(&lane_scoped(
            &frag("list_messages_threadSince"),
            REPLIES,
            &m,
        )),
        thread_latest: wrap(&lane_scoped(
            &frag("list_messages_threadLatest"),
            REPLIES,
            &m,
        )),
        has_older_thread: lane_scoped(
            &frag("has_older_thread"),
            "thread_root_id = $2::uuid and",
            &lane.cond("lane"),
        ),
        work_of: lane == FeedLane::Work,
    }
}

/// 작업 로그 글 → 어느 일의 글인가(CL-9 N5). `$1` 스레드 머리, `$2` 글 id 들.
///
/// - 위임 글은 그 글이 낳은 하위 작업(담당 순 첫째)이다. 글과 **같은 트랜잭션**에서 선 작업만 본다 — 두 행의 `created_at` 은 모두 그
///   트랜잭션의 `now()` 라 같다. 커밋 뒤 따로 선 작업(240 전·되돌린 갈래)은 시각이 달라 걸리지 않고, 예전처럼 글의 칸을 읽는다.
/// - 그 밖의 글은 글에 적힌 `message.work_id`(240) 그대로다. 예전 판이 하위 작업으로 고쳐 적은 위임 글도 위와 같은 작업이 나온다.
///
/// 그 일이 위임이 낳은 작업이면 위임 id·계획 단계를 같이 준다. 어느 쪽도 없는 글은 행이 없고 `work` 는 null 이다.
pub const WORK_OF_SQL: &str = "select m.id::text, w.id::text, w.delegation_id::text, d.plan_step_id \
     from message m \
     left join lateral (select g.id from work g \
          where g.source_message_id = m.id and g.delegation_id is not null and g.created_at = m.created_at \
          order by g.assignee_account_id limit 1) made on true \
     join work w on w.id = coalesce(made.id, m.work_id) \
     left join team_delegation d on d.id = w.delegation_id \
     where m.id = any($2::uuid[]) and m.thread_root_id = $1::uuid and w.thread_root_id = $1::uuid";

/// 행 본문(JSON 객체 글자)에 키 하나를 붙인다. 이미 그 키가 있으면 값을 바꾼다 — 키가 둘이 되지 않는다.
/// 없으면 끝 `}` 앞에 이어 붙여 다른 키의 차례를 그대로 둔다.
pub(crate) fn put_key(body: &mut String, key: &str, value: &Value) {
    let has = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.as_object().map(|o| o.contains_key(key)));
    match has {
        Some(false) => {
            if let Some(stripped) = body.strip_suffix('}') {
                let empty = stripped.trim_end().ends_with('{');
                let mut b = String::with_capacity(body.len() + key.len() + 64);
                b.push_str(stripped);
                if !empty {
                    b.push(',');
                }
                b.push_str(&Value::from(key).to_string());
                b.push(':');
                b.push_str(&value.to_string());
                b.push('}');
                *body = b;
            }
        }
        Some(true) => {
            if let Ok(Value::Object(mut o)) = serde_json::from_str::<Value>(body) {
                o.insert(key.to_owned(), value.clone());
                *body = Value::Object(o).to_string();
            }
        }
        // 객체가 아니면 건드리지 않는다.
        None => {}
    }
}

/// 작업 로그 행마다 `work: {id, delegationId, planStepId}` 를 붙인다(일에 안 붙은 글은 `work: null`). 머리 행은 건드리지 않는다.
async fn attach_work_of(pool: &PgPool, root: &str, rows: &mut [Row]) -> Result<(), sqlx::Error> {
    let ids: Vec<String> = rows
        .iter()
        .filter(|r| !r.is_root && r.thread_root_id.is_some())
        .map(|r| r.id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let got: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(WORK_OF_SQL)
        .bind(root)
        .bind(&ids)
        .fetch_all(pool)
        .await?;
    let by: HashMap<String, (String, Option<String>, Option<String>)> =
        got.into_iter().map(|(m, w, d, s)| (m, (w, d, s))).collect();
    for r in rows.iter_mut() {
        if r.is_root || r.thread_root_id.is_none() {
            continue;
        }
        let work = match by.get(&r.id) {
            Some((w, d, step)) => {
                serde_json::json!({"id": w, "delegationId": d, "planStepId": step})
            }
            None => Value::Null,
        };
        put_key(&mut r.body, "work", &work);
    }
    Ok(())
}

/// since 갈래 문장에 「작성자 = 나, `meta.turnId` = 그 턴」 조건을 더한다 — 러너가 턴 뒤·턴 도중에 「이 턴이 무엇을 올렸나」를 물을 때
/// 스레드 전체를 쪽으로 넘겨 읽지 않게(30명이 한 스레드에 답하면 첫 쪽 밖의 내 글을 못 봤다). 기준 조건(`anchor`)이 문장에 하나도 없으면
/// 골든 문장이 바뀐 것이다 — 조용히 조건 없는 문장을 쓰지 않도록 시작할 때 터뜨린다.
fn turn_scoped(branch: &str, anchor: &str, author: &str, turn: &str) -> String {
    assert!(
        branch.contains(anchor),
        "turn_scoped: 기준 조건 `{anchor}` 이 없다"
    );
    branch.replace(
        anchor,
        &format!("{anchor} m.author_id = {author}::uuid and m.meta->>'turnId' = {turn} and"),
    )
}

/// `message.read` 의 선택 거르기(TC2+CL-7). 모든 칸이 비면 거르기가 아니다([`ListFilter::is_empty`]) — 옛 문장 그대로 읽는다.
/// 칸끼리는 「그리고」, 한 칸 안의 목록은 「또는」이다.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ListFilter {
    /// 작성자 계정 종류(`account.kind`: `human`·`agent`). kind `system` 줄의 작성자는 그 줄을 일으킨 계정이라 같이 걸린다 —
    /// 사람이 쓴 글만 원하면 `kinds: ["user"]` 를 함께 준다.
    pub author_kind: Option<String>,
    /// 글 kind(`user`·`system`·`progress`·`wake`).
    pub kinds: Option<Vec<String>>,
    /// `meta.kind`(보고 `report`·위임 `delegation`·카드 `ask`·목적 다시 알림 `wake` …). meta.kind 가 없는 글은 걸리지 않는다.
    pub meta_kinds: Option<Vec<String>>,
    /// 뺄 `meta.kind` — meta.kind 가 없는 글은 남는다. 서버의 목적 다시 알림 줄은 글 kind 가 `user` 이고 meta.kind 가 `wake` 다.
    pub exclude_meta_kinds: Option<Vec<String>>,
    /// 칸 표지(`human`·`work`). 표지 없는 글(옛 글·표지를 안 찍는 입구·스위치 꺼짐)은 `unset` 을 적을 때만 걸린다.
    pub lanes: Option<Vec<String>>,
    /// 계획 단계 id — (스레드, 단계)에 묶인 글: 그 단계에 이은 글·카드(`links`), 그 단계로 넘긴 위임 글, 그 위임을 닫은 글.
    /// 단계 id 는 스레드마다 따로라 스레드 머리(`threadRootId`)와 함께만 쓴다.
    pub plan_step: Option<String>,
}

impl ListFilter {
    pub fn is_empty(&self) -> bool {
        *self == ListFilter::default()
    }

    /// 문장에 묶는 jsonb 한 덩이 — 빈 칸은 키를 싣지 않는다(문장은 키가 없으면 그 조건을 건너뛴다). `root` 는 단계 조건의 스레드.
    fn to_param(&self, root: Option<&str>) -> Value {
        let mut o = Map::new();
        let mut put = |k: &str, v: Option<Value>| {
            if let Some(v) = v {
                o.insert(k.to_owned(), v);
            }
        };
        put("authorKind", self.author_kind.clone().map(Value::from));
        put("kinds", self.kinds.clone().map(Value::from));
        put("metaKinds", self.meta_kinds.clone().map(Value::from));
        put(
            "excludeMetaKinds",
            self.exclude_meta_kinds.clone().map(Value::from),
        );
        put("lanes", self.lanes.clone().map(Value::from));
        put("planStepId", self.plan_step.clone().map(Value::from));
        put("root", root.map(Value::from));
        Value::Object(o)
    }
}

/// 거르기 조건 — `{p}` 는 [`ListFilter::to_param`] 을 묶은 자리. 키가 없는 칸은 참이다. 단계 조건은 스레드 머리(`root`)가 있어야 걸린다
/// (없으면 거짓 — 도구가 먼저 거절한다).
const FILTER_COND: &str = "({p}::jsonb->>'authorKind' is null or exists (\
  select 1 from account fa where fa.id = m.author_id and fa.kind = {p}::jsonb->>'authorKind')) and \
({p}::jsonb->'kinds' is null or m.kind in (select jsonb_array_elements_text({p}::jsonb->'kinds'))) and \
({p}::jsonb->'metaKinds' is null or m.meta->>'kind' in (select jsonb_array_elements_text({p}::jsonb->'metaKinds'))) and \
({p}::jsonb->'excludeMetaKinds' is null or coalesce(m.meta->>'kind', '') not in (\
  select jsonb_array_elements_text({p}::jsonb->'excludeMetaKinds'))) and \
({p}::jsonb->'lanes' is null or coalesce(m.lane, 'unset') in (select jsonb_array_elements_text({p}::jsonb->'lanes'))) and \
({p}::jsonb->>'planStepId' is null or m.id in (\
  select d.message_id from team_delegation d \
   where d.thread_root_id = ({p}::jsonb->>'root')::uuid and d.plan_step_id = {p}::jsonb->>'planStepId' \
  union all \
  select i.closed_by_message_id from team_delegation d join team_delegation_item i on i.delegation_id = d.id \
   where d.thread_root_id = ({p}::jsonb->>'root')::uuid and d.plan_step_id = {p}::jsonb->>'planStepId' \
     and i.closed_by_message_id is not null \
  union all \
  select (l->>coalesce(case l->>'kind' when 'card' then 'messageId' when 'message' then 'id' end, '-'))::uuid \
    from thread_plan tp, jsonb_array_elements(tp.doc->'steps') st, jsonb_array_elements(coalesce(st->'links', '[]'::jsonb)) l \
   where tp.root_id = ({p}::jsonb->>'root')::uuid and st->>'id' = {p}::jsonb->>'planStepId' \
     and l->>'kind' in ('card', 'message'))) and";

/// since 갈래 문장에 거르기 조건([`FILTER_COND`])을 더한다 — [`turn_scoped`] 와 같은 자리(기준 조건 바로 뒤). 기준 조건이 없으면 골든
/// 문장이 바뀐 것이니 시작할 때 터뜨린다.
fn filter_scoped(branch: &str, anchor: &str, param: &str) -> String {
    assert!(
        branch.contains(anchor),
        "filter_scoped: 기준 조건 `{anchor}` 이 없다"
    );
    branch.replace(
        anchor,
        &format!("{anchor} {}", FILTER_COND.replace("{p}", param)),
    )
}

fn is_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 13 | 18 | 23 => *c == b'-',
            _ => c.is_ascii_hexdigit(),
        })
}

/// JS `Number(string)` — zod `z.coerce.number()` 가 부르는 것. 빈 문자열(공백만)은 0, `0x`·`0o`·`0b`, `Infinity`.
fn js_number(raw: &str) -> f64 {
    let s = raw.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if s.is_empty() {
        return 0.0;
    }
    let radix = |p: &str, r: u32| -> f64 {
        if p.is_empty() || !p.chars().all(|c| c.is_digit(r)) {
            return f64::NAN;
        }
        p.chars()
            .fold(0.0, |acc, c| acc * r as f64 + c.to_digit(r).unwrap() as f64)
    };
    let low = s.to_ascii_lowercase();
    if let Some(p) = low.strip_prefix("0x") {
        return radix(p, 16);
    }
    if let Some(p) = low.strip_prefix("0o") {
        return radix(p, 8);
    }
    if let Some(p) = low.strip_prefix("0b") {
        return radix(p, 2);
    }
    match s {
        "Infinity" | "+Infinity" => return f64::INFINITY,
        "-Infinity" => return f64::NEG_INFINITY,
        _ => {}
    }
    // JS 십진 리터럴: 부호? 숫자들 [. 숫자들] [e 부호? 숫자들] — Rust 의 "inf"·"nan" 은 받지 않는다.
    let ok = {
        let b = s.trim_start_matches(['+', '-']);
        let (mant, exp) = match b.find(['e', 'E']) {
            Some(i) => (&b[..i], Some(&b[i + 1..])),
            None => (b, None),
        };
        let digits = mant.chars().filter(|c| c.is_ascii_digit()).count();
        let mant_ok = digits > 0
            && mant.chars().all(|c| c.is_ascii_digit() || c == '.')
            && mant.matches('.').count() <= 1;
        let exp_ok = exp.is_none_or(|e| {
            let e = e.strip_prefix(['+', '-']).unwrap_or(e);
            !e.is_empty() && e.chars().all(|c| c.is_ascii_digit())
        });
        s.len() - b.len() <= 1 && mant_ok && exp_ok
    };
    if ok {
        s.parse::<f64>().unwrap_or(f64::NAN)
    } else {
        f64::NAN
    }
}

#[derive(Debug, Default, PartialEq)]
struct Query {
    since: Option<i64>,
    before: Option<i64>,
    around: Option<i64>,
    limit: Option<i64>,
    thread: Option<String>,
    feed: bool,
    /// CL-9 N4 — 스레드 피드 칸(`lane=human|work`). 스레드(`thread=`)와만 쓴다.
    lane: Option<FeedLane>,
}

/// TS 의 zod 쿼리 검사와 같은 판정. 모르는 키는 버린다(zod strip). 같은 키가 둘 이상이면 배열이라 zod 가 거절한다.
fn parse_query(raw: Option<&str>) -> Result<Query, &'static str> {
    let mut seen: HashMap<String, Vec<String>> = HashMap::new();
    for (k, v) in crate::directory::form_pairs(raw.unwrap_or("")) {
        seen.entry(k).or_default().push(v);
    }
    let one = |k: &str| -> Result<Option<&str>, &'static str> {
        match seen.get(k).map(Vec::as_slice) {
            None => Ok(None),
            Some([v]) => Ok(Some(v.as_str())),
            Some(_) => Err("repeated query key"),
        }
    };
    let int = |k: &str, min: f64, max: Option<f64>| -> Result<Option<i64>, &'static str> {
        let Some(v) = one(k)? else { return Ok(None) };
        let n = js_number(v);
        if !n.is_finite() || n.fract() != 0.0 || n < min || max.is_some_and(|m| n > m) {
            return Err("bad number");
        }
        if n > i64::MAX as f64 {
            return Err("number out of range");
        }
        Ok(Some(n as i64))
    };
    let q = Query {
        since: int("since", 0.0, None)?,
        before: int("before", 0.0, None)?,
        around: int("around", 0.0, None)?,
        limit: int("limit", 1.0, Some(500.0))?,
        thread: match one("thread")? {
            None => None,
            Some(t) if is_uuid(t) => Some(t.to_string()),
            Some(_) => return Err("thread: invalid uuid"),
        },
        feed: match one("feed")? {
            None => false,
            Some("1") => true,
            Some(_) => return Err("feed: must be 1"),
        },
        lane: match one("lane")? {
            None => None,
            Some("human") => Some(FeedLane::Chat),
            Some("work") => Some(FeedLane::Work),
            Some(_) => return Err("lane: must be human or work"),
        },
    };
    if q.lane.is_some() && q.thread.is_none() {
        return Err("lane goes with thread (the two feeds are per thread)");
    }
    if [q.before, q.since, q.around].iter().flatten().count() > 1 {
        return Err("before, since and around are different directions — send one");
    }
    if q.feed && (q.before.is_none() || q.thread.is_some()) {
        return Err("feed=1 goes with before on a channel page (not with since, around or thread)");
    }
    Ok(q)
}

// ── 계획판 진행률(shared/planGraph.ts 이식) ───────────────────────────────────

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: i64,
    pub total: i64,
    pub active: i64,
    pub blocked: i64,
    pub waiting: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Linked {
    Hidden,
    Shown(Progress),
}

/// JS 참값인 문자열만(빈 문자열·null·없음은 거짓).
fn truthy_str(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.is_empty())
}

fn str_list(v: &Value) -> Vec<&str> {
    v.as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// 골든 문장이 읽는 문서 칸(`doc`)을 요약 칸(`digest`, 마이그 211)으로 바꾼다 — 칸 이름은 `doc` 그대로 내보낸다.
/// 요약은 [`derive_plan`]·[`linked_roots`]·멈춘 단계 세기가 읽는 칸(그룹 id·dependsOn·linkedRootId, 단계 id·state·groupId·
/// dependsOn)만 담으므로 진행률은 문서로 센 것과 같다. 목록 한 쪽·연결 자식처럼 **여러 계획을 한 번에** 읽는 길은 이 칸만 읽는다.
/// `needle` 은 문장에서 문서 칸을 고르는 조각(앞뒤 구분자 포함)이고 한 번만 나와야 한다.
pub(crate) fn digest_frag(frag: &str, needle: &str) -> String {
    assert_eq!(
        frag.matches(needle).count(),
        1,
        "golden fragment: {needle:?}"
    );
    frag.replacen(needle, &needle.replace("doc", "digest as doc"), 1)
}

/// 목록이 계획 진행률을 읽는 두 문장(계획들 · 연결 자식들, 둘 다 `$1` 루트들) — DB 시험이 실제 표에서 돌려 본다.
#[doc(hidden)]
pub fn plan_progress_sqls() -> (&'static str, &'static str) {
    let s = sql();
    (s.plans.as_str(), s.children.as_str())
}

/// 계획에 연결된 자식 스레드 id 들(그룹 순서, 중복 없음) — TS `linkedRoots`.
pub fn linked_roots(doc: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in doc["groups"].as_array().into_iter().flatten() {
        if let Some(id) = truthy_str(&g["linkedRootId"])
            && !out.iter().any(|o| o == id)
        {
            out.push(id.to_string());
        }
    }
    out
}

/// TS `derivePlan` 의 노드 하나 — `{ derived, waitingOn, startedEarly }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DerivedNode {
    pub derived: String,
    pub waiting_on: Vec<String>,
    pub started_early: bool,
}

/// JS 객체의 「정수 색인」 키(`"0"`·`"12"`, 앞자리 0 없음, 2^32-1 미만)인가 — 그런 키는 넣은 순서와 상관없이 맨 앞에 오름차순으로 선다.
fn js_index_key(k: &str) -> Option<u32> {
    if k.is_empty() || (k.len() > 1 && k.starts_with('0')) || !k.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    k.parse::<u32>().ok().filter(|n| *n != u32::MAX)
}

/// TS `derivePlan(doc, linked)` — 노드 id 마다 파생 상태. 순서는 TS 결과 객체의 키 순서다(그룹 뒤 단계, 같은 id 는 처음 자리에
/// 나중 값, 정수 꼴 키는 맨 앞).
pub fn derive_plan(doc: &Value, linked: &HashMap<String, Linked>) -> Vec<(String, DerivedNode)> {
    const ZERO: Progress = Progress {
        done: 0,
        total: 0,
        active: 0,
        blocked: 0,
        waiting: 0,
    };
    let empty = Vec::new();
    let groups_v = doc["groups"].as_array().unwrap_or(&empty);
    let steps_v = doc["steps"].as_array().unwrap_or(&empty);
    let gid = |g: &Value| g["id"].as_str().unwrap_or("").to_string();
    let groups: HashMap<String, &Value> = groups_v.iter().map(|g| (gid(g), g)).collect();
    let steps: HashMap<String, &Value> = steps_v.iter().map(|s| (gid(s), s)).collect();
    let mut steps_of: HashMap<&str, Vec<&Value>> = HashMap::new();
    for s in steps_v {
        if let Some(g) = truthy_str(&s["groupId"]) {
            steps_of.entry(g).or_default().push(s);
        }
    }
    let linked_of = |g: &Value| -> Linked {
        truthy_str(&g["linkedRootId"])
            .and_then(|id| linked.get(id).copied())
            .unwrap_or(Linked::Shown(ZERO))
    };

    struct Done<'a> {
        memo: HashMap<String, bool>,
        busy: HashSet<String>,
        groups: &'a HashMap<String, &'a Value>,
        steps: &'a HashMap<String, &'a Value>,
        steps_of: &'a HashMap<&'a str, Vec<&'a Value>>,
    }
    fn is_done(d: &mut Done, id: &str, linked_of: &dyn Fn(&Value) -> Linked) -> bool {
        if let Some(m) = d.memo.get(id) {
            return *m;
        }
        if d.busy.contains(id) {
            return false;
        }
        d.busy.insert(id.to_string());
        let mut done = false;
        if let Some(s) = d.steps.get(id) {
            done = s["state"].as_str() == Some("done");
        } else if let Some(g) = d.groups.get(id).copied() {
            if truthy_str(&g["linkedRootId"]).is_some() {
                done = matches!(linked_of(g), Linked::Shown(p) if p.total > 0 && p.done == p.total);
            } else {
                let members: Vec<String> = d
                    .steps_of
                    .get(id)
                    .map(|m| {
                        m.iter()
                            .map(|s| s["id"].as_str().unwrap_or("").to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                done = !members.is_empty() && members.iter().all(|m| is_done(d, m, linked_of));
            }
        }
        d.busy.remove(id);
        d.memo.insert(id.to_string(), done);
        done
    }
    let mut d = Done {
        memo: HashMap::new(),
        busy: HashSet::new(),
        groups: &groups,
        steps: &steps,
        steps_of: &steps_of,
    };
    let pending_deps = |d: &mut Done, deps: Vec<&str>| -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for x in deps {
            if !out.iter().any(|o| o == x) && !is_done(d, x, &linked_of) {
                out.push(x.to_string());
            }
        }
        out
    };

    let mut step_nodes: Vec<(String, DerivedNode)> = Vec::new();
    for s in steps_v {
        let parent = truthy_str(&s["groupId"]).and_then(|g| groups.get(g).copied());
        let mut deps = str_list(&s["dependsOn"]);
        if let Some(p) = parent {
            deps.extend(str_list(&p["dependsOn"]));
        }
        let waiting_on = pending_deps(&mut d, deps);
        let state = s["state"].as_str().unwrap_or("").to_string();
        let node = if state == "pending" {
            DerivedNode {
                derived: if waiting_on.is_empty() {
                    "ready"
                } else {
                    "waiting"
                }
                .into(),
                waiting_on,
                started_early: false,
            }
        } else {
            let started_early = !waiting_on.is_empty();
            DerivedNode {
                derived: state,
                waiting_on,
                started_early,
            }
        };
        step_nodes.push((gid(s), node));
    }
    // TS `result` — 그룹 먼저 넣고 단계가 뒤에 덮는다. 같은 키는 처음 자리에 나중 값.
    let mut out: Vec<(String, DerivedNode)> = Vec::with_capacity(groups_v.len() + steps_v.len());
    // 자리표로 찾는다 — 노드마다 앞을 훑으면 노드 수의 제곱이 된다.
    let mut slot_of: HashMap<String, usize> = HashMap::with_capacity(out.capacity());
    let mut put = |out: &mut Vec<(String, DerivedNode)>, id: String, node: DerivedNode| {
        match slot_of.get(&id) {
            Some(&i) => out[i].1 = node,
            None => {
                slot_of.insert(id.clone(), out.len());
                out.push((id, node));
            }
        }
    };
    for g in groups_v {
        let id = gid(g);
        let waiting_on = pending_deps(&mut d, str_list(&g["dependsOn"]));
        let derived = if truthy_str(&g["linkedRootId"]).is_some() {
            match linked_of(g) {
                Linked::Hidden => {
                    put(
                        &mut out,
                        id,
                        DerivedNode {
                            derived: "hidden".into(),
                            waiting_on,
                            started_early: false,
                        },
                    );
                    continue;
                }
                Linked::Shown(p) => {
                    if is_done(&mut d, &id, &linked_of) {
                        "done"
                    } else if p.blocked > 0 {
                        "blocked"
                    } else if p.active > 0 || p.done > 0 {
                        "active"
                    } else if !waiting_on.is_empty() {
                        "waiting"
                    } else {
                        "ready"
                    }
                }
            }
        } else {
            let members: Vec<&str> = steps_of
                .get(id.as_str())
                .map(|m| {
                    m.iter()
                        .map(|s| s["state"].as_str().unwrap_or(""))
                        .collect()
                })
                .unwrap_or_default();
            if is_done(&mut d, &id, &linked_of) {
                "done"
            } else if members.contains(&"blocked") {
                "blocked"
            } else if members.contains(&"active") || members.contains(&"done") {
                "active"
            } else if !waiting_on.is_empty() {
                "waiting"
            } else {
                "ready"
            }
        };
        let started = matches!(derived, "done" | "blocked" | "active");
        let started_early = started && !waiting_on.is_empty();
        put(
            &mut out,
            id,
            DerivedNode {
                derived: derived.into(),
                waiting_on,
                started_early,
            },
        );
    }
    for (id, node) in step_nodes {
        put(&mut out, id, node);
    }
    // 정수 꼴 키는 맨 앞 오름차순(안정 정렬이라 나머지는 넣은 순서 그대로).
    out.sort_by_key(|(k, _)| match js_index_key(k) {
        Some(n) => (0, n),
        None => (1, 0),
    });
    out
}

/// TS `planProgress(doc, linked)` — `derivePlan` 의 파생 상태로 단위를 센다.
pub fn plan_progress(doc: &Value, linked: &HashMap<String, Linked>) -> Progress {
    let empty = Vec::new();
    let groups_v = doc["groups"].as_array().unwrap_or(&empty);
    let steps_v = doc["steps"].as_array().unwrap_or(&empty);
    let gid = |g: &Value| g["id"].as_str().unwrap_or("").to_string();
    let derived: HashMap<String, String> = derive_plan(doc, linked)
        .into_iter()
        .map(|(k, n)| (k, n.derived))
        .collect();
    let mut units: Vec<String> = steps_v.iter().map(gid).collect();
    units.extend(
        groups_v
            .iter()
            .filter(|g| truthy_str(&g["linkedRootId"]).is_some())
            .map(gid),
    );
    let mut p = Progress {
        total: units.len() as i64,
        ..Default::default()
    };
    for id in &units {
        match derived.get(id).map(String::as_str) {
            Some("done") => p.done += 1,
            Some("active") => p.active += 1,
            Some("blocked") => p.blocked += 1,
            Some("waiting") => p.waiting += 1,
            _ => {}
        }
    }
    p
}

struct Row {
    body: String,
    id: String,
    seq: i64,
    thread_root_id: Option<String>,
    is_root: bool,
}

/// 계획들의 처분 스냅숏 칸과 DB 의 지금(epoch 초) — `$1` 루트들.
const DISPOSES_SQL: &str = "select root_id::text, dispose::text, extract(epoch from now())::int8 \
     from thread_plan where root_id = any($1::uuid[])";

/// 루트 → 미처분 단계 수. 읽지 못하면(그 칸 권한이 없는 풀 등) `None` — 진행률은 그대로 내고 수만 빠진다.
/// 트랜잭션 안에서는 부르지 않는다(실패한 문장이 트랜잭션을 깬다).
async fn undisposed_counts(
    conn: &mut sqlx::PgConnection,
    roots: &[String],
    plans: &HashMap<String, (String, Value, i64, String)>,
) -> Option<HashMap<String, usize>> {
    use super::plan_dispose_snapshot::{Snapshot, view_count};
    let rows: Vec<(String, String, i64)> = sqlx::query_as(DISPOSES_SQL)
        .bind(roots)
        .fetch_all(&mut *conn)
        .await
        .ok()?;
    Some(
        rows.into_iter()
            .filter_map(|(root, raw, now)| {
                let (_, doc, _, _) = plans.get(&root)?;
                let snap = Snapshot::parse(&serde_json::from_str::<Value>(&raw).ok()?);
                let n = view_count(doc, &snap, now);
                Some((root, n))
            })
            .collect(),
    )
}

/// 머리 행의 `planProgress` 값. `undisposed`(미처분 단계 수 — 「손볼 곳」)는 읽었을 때만 붙는다 — 키가 없으면 「모른다」다.
fn progress_value(p: &Progress, rev: i64, updated: &str, undisposed: Option<usize>) -> Value {
    let mut o = Map::new();
    o.insert("done".into(), p.done.into());
    o.insert("total".into(), p.total.into());
    o.insert("active".into(), p.active.into());
    o.insert("blocked".into(), p.blocked.into());
    o.insert("waiting".into(), p.waiting.into());
    o.insert("rev".into(), rev.into());
    o.insert("updatedAt".into(), updated.into());
    if let Some(n) = undisposed {
        o.insert("undisposed".into(), n.into());
    }
    Value::Object(o)
}

/// TS `attachPlanProgress` — 머리 행마다 `planProgress`(계획 없으면 null). 쿼리는 최대 둘(계획들, 연결 자식들).
/// `with_undisposed` 면 미처분 단계 수도 읽어 `planProgress.undisposed` 로 싣는다(쿼리 하나 더).
async fn attach_plan_progress(
    conn: &mut sqlx::PgConnection,
    rows: &mut [Row],
    with_undisposed: bool,
) -> Result<(), sqlx::Error> {
    let roots: Vec<String> = rows
        .iter()
        .filter(|r| r.is_root)
        .map(|r| r.id.clone())
        .collect();
    if roots.is_empty() {
        return Ok(());
    }
    let s = sql();
    let plan_rows: Vec<(String, String, String, i64, String)> = sqlx::query_as(s.plans.as_str())
        .bind(&roots)
        .fetch_all(&mut *conn)
        .await?;
    let mut plans: HashMap<String, (String, Value, i64, String)> = HashMap::new();
    let mut children: Vec<String> = Vec::new();
    for (root, channel, doc, rev, updated) in plan_rows {
        let doc: Value = serde_json::from_str(&doc).unwrap_or(Value::Null);
        for c in linked_roots(&doc) {
            if !children.contains(&c) {
                children.push(c);
            }
        }
        plans.insert(root, (channel, doc, rev, updated));
    }
    // 자식: (채널, 공개인가, 진행률 — 계획이 없으면 None). 자식의 연결 그룹은 다시 풀지 않는다(1단).
    let mut facts: HashMap<String, (String, bool, Option<Progress>)> = HashMap::new();
    if !children.is_empty() {
        let child_rows: Vec<(String, String, Option<String>, bool)> =
            sqlx::query_as(s.children.as_str())
                .bind(&children)
                .fetch_all(&mut *conn)
                .await?;
        let none = HashMap::new();
        for (id, channel, doc, public) in child_rows {
            let progress = doc
                .and_then(|d| serde_json::from_str::<Value>(&d).ok())
                .filter(|d| !d.is_null())
                .map(|d| plan_progress(&d, &none));
            facts.insert(id, (channel, public, progress));
        }
    }
    let counts = if with_undisposed && !plans.is_empty() {
        undisposed_counts(conn, &roots, &plans).await
    } else {
        None
    };
    for r in rows.iter_mut().filter(|r| r.is_root) {
        let pp = match plans.get(&r.id) {
            None => Value::Null,
            Some((channel, doc, rev, updated)) => {
                let mut map = HashMap::new();
                for id in linked_roots(doc) {
                    let l = match facts.get(&id) {
                        Some((c, public, progress)) if *public || c == channel => {
                            Linked::Shown(progress.unwrap_or_default())
                        }
                        _ => Linked::Hidden,
                    };
                    map.insert(id, l);
                }
                let n = counts.as_ref().map(|m| m.get(&r.id).copied().unwrap_or(0));
                progress_value(&plan_progress(doc, &map), *rev, updated, n)
            }
        };
        // 행 JSON 의 맨 끝 `}` 앞에 끼운다 — 칸 순서를 지키려고 다시 파싱하지 않는다.
        if r.body.ends_with('}') {
            r.body.pop();
            r.body.push_str(",\"planProgress\":");
            r.body.push_str(&pp.to_string());
            r.body.push('}');
        }
    }
    attach_thread_title(conn, rows, &roots).await
}

/// 스레드 제목(마이그 250) — 제목이 적힌 머리 행에만 `threadTitle: { agent, manual }` 을 단다(없으면 키가 없다 → 앱은 규칙 제목).
/// 계획판 목표는 여기 싣지 않는다 — 앱이 계획판을 읽은 자리에서 끼운다.
async fn attach_thread_title(
    conn: &mut sqlx::PgConnection,
    rows: &mut [Row],
    roots: &[String],
) -> Result<(), sqlx::Error> {
    let got: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "select thread_root_id::text, agent_title, manual_title from thread_title \
         where thread_root_id = any($1::uuid[]) and (agent_title is not null or manual_title is not null)",
    )
    .bind(roots)
    .fetch_all(&mut *conn)
    .await?;
    if got.is_empty() {
        return Ok(());
    }
    let titles: HashMap<String, Value> = got
        .into_iter()
        .map(|(id, agent, manual)| {
            (
                id,
                super::thread_title::TitleRow { agent, manual }.to_json(),
            )
        })
        .collect();
    for r in rows.iter_mut().filter(|r| r.is_root) {
        if let Some(t) = titles.get(&r.id)
            && r.body.ends_with('}')
        {
            r.body.pop();
            r.body.push_str(",\"threadTitle\":");
            r.body.push_str(&t.to_string());
            r.body.push('}');
        }
    }
    Ok(())
}

/// 글 하나(`GET /messages/{id}`)에 목록과 같은 `threadTitle` 을 단다 — 제목은 머리 글에만 있으므로 답글·제목 없는 글은 그대로다.
pub(crate) async fn attach_title_of(
    pool: &PgPool,
    id: &str,
    body: &mut String,
) -> Result<(), sqlx::Error> {
    let got: Option<(Option<String>, Option<String>)> = sqlx::query_as(
        "select agent_title, manual_title from thread_title where thread_root_id = $1::uuid \
         and (agent_title is not null or manual_title is not null)",
    )
    .bind(id)
    .fetch_optional(pool)
    .await?;
    if let Some((agent, manual)) = got {
        let t = super::thread_title::TitleRow { agent, manual }.to_json();
        put_key(body, "threadTitle", &t);
    }
    Ok(())
}

/// 작업 기록 줄 — 답글 수(`thread_stat.human_reply_count`)가 **세지 않는** 줄이다(마이그 239 의 여집합: 진행·깨움 줄과 작업 로그 칸).
/// 뿌리마다 `(thread_root_id, seq)` 색인의 양 끝에서 첫 줄만 짚는다 — 스레드를 통째로 읽지 않는다.
const WORK_LOG_SQL: &str = "select r.id::text, f.at, l.at from unnest($1::uuid[]) r(id) \
     cross join lateral (select to_char(m.created_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') as at from message m \
       where m.thread_root_id = r.id and m.deleted_at is null \
         and (m.kind in ('progress', 'wake') or coalesce(m.lane, 'human') = 'work') order by m.seq limit 1) f \
     cross join lateral (select to_char(m.created_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') as at from message m \
       where m.thread_root_id = r.id and m.deleted_at is null \
         and (m.kind in ('progress', 'wake') or coalesce(m.lane, 'human') = 'work') order by m.seq desc limit 1) l";

/// 채널 목록의 머리 행에 `workLog: { firstAt, lastAt }` — 작업 기록의 처음·끝 시각. 기록이 있는 머리에만 단다
/// (활동 수 > 답글 수). 그 밖의 머리는 묻지도 않는다.
async fn attach_work_log(pool: &PgPool, rows: &mut [Row]) -> Result<(), sqlx::Error> {
    let ids: Vec<String> = rows
        .iter()
        .filter(|r| r.is_root)
        .filter(|r| {
            serde_json::from_str::<Value>(&r.body).is_ok_and(|v| {
                v["activityCount"].as_i64().unwrap_or(0) > v["replyCount"].as_i64().unwrap_or(0)
            })
        })
        .map(|r| r.id.clone())
        .collect();
    if ids.is_empty() {
        return Ok(());
    }
    let got: HashMap<String, (String, String)> =
        sqlx::query_as::<_, (String, String, String)>(WORK_LOG_SQL)
            .bind(&ids)
            .fetch_all(pool)
            .await?
            .into_iter()
            .map(|(id, first, last)| (id, (first, last)))
            .collect();
    for r in rows.iter_mut() {
        if let Some((first, last)) = got.get(&r.id) {
            put_key(
                &mut r.body,
                "workLog",
                &serde_json::json!({ "firstAt": first, "lastAt": last }),
            );
        }
    }
    Ok(())
}

/// 채널 최신 쪽을 REST 가 주는 모양 그대로(작업 기록 시각까지) — DB 시험이 쓴다. 가시성은 부른 쪽이 본다.
pub async fn latest_rest_rows(pool: &PgPool, channel: &str) -> Result<Vec<String>, sqlx::Error> {
    let mut rows = fetch_rows(pool, channel, &Query::default()).await?;
    attach_work_log(pool, &mut rows).await?;
    Ok(rows.into_iter().map(|r| r.body).collect())
}

/// TS `readListRow` — 목록에 보이는 모양 그대로 한 행(자리표시자 포함, 머리면 `planProgress` 까지). 목록에서 사라졌으면 None.
/// 지우기(`msg_delete.rs`)가 「지운 자리가 남았나」를 판정 규칙을 다시 쓰지 않고 묻는 길이다.
pub(crate) async fn read_list_row(
    conn: &mut sqlx::PgConnection,
    channel: &str,
    id: &str,
) -> Result<Option<String>, sqlx::Error> {
    let got = sqlx::query_as::<_, (String, String, i64, Option<String>, bool)>(
        sql().read_list_row.as_str(),
    )
    .bind(channel)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((body, id, seq, thread_root_id, is_root)) = got else {
        return Ok(None);
    };
    let mut rows = [Row {
        body,
        id,
        seq,
        thread_root_id,
        is_root,
    }];
    // 쓰기 트랜잭션 안에서 불린다 — 멈춤 수는 읽지 않는다(키가 없으면 앱은 「모른다」로 읽어 앞 값을 지킨다).
    attach_plan_progress(conn, &mut rows, false).await?;
    let [mut row] = rows;
    super::card_ui::attach(&mut row.body);
    super::ui_check::attach(conn, &mut row.body).await;
    Ok(Some(row.body))
}

async fn exists(
    pool: &PgPool,
    q: &'static str,
    binds: (&str, Option<&str>, i64),
) -> Result<bool, sqlx::Error> {
    let mut query = sqlx::query_scalar::<_, i32>(q).bind(binds.0);
    if let Some(t) = binds.1 {
        query = query.bind(t);
    }
    Ok(query.bind(binds.2).fetch_optional(pool).await?.is_some())
}

/// 본문 줄(feed) 페이지 한 번의 최대 줄 수.
pub(crate) const FEED_LIMIT_MAX: i64 = 100;

/// `GET /channels/{id}/messages`.
/// 갈래를 골라 행을 읽고 `planProgress` 를 붙인다 — REST 목록과 MCP `message.read`(S5.3 C4a-3)가 같이 쓴다.
async fn fetch_rows(pool: &PgPool, id: &str, q: &Query) -> Result<Vec<Row>, sqlx::Error> {
    fetch_rows_with(pool, id, q, super::thread_plan_read::dispose_view_on()).await
}

/// [`fetch_rows`] 의 몸통 — `with_undisposed` 면 머리 행에 미처분 단계 수도 싣는다(스위치와 떼어 시험한다).
async fn fetch_rows_with(
    pool: &PgPool,
    id: &str,
    q: &Query,
    with_undisposed: bool,
) -> Result<Vec<Row>, sqlx::Error> {
    let s = sql();
    // 본문 줄(feed) 페이지는 줄마다 스레드 집계를 붙인다 — 이미 배포된 앱이 450 줄을 물어도 100 줄로 자른다.
    // 받은 줄이 적으면 `hasMore` 가 참으로 남아 앱이 이어 받는다.
    let limit = q.limit.unwrap_or(200).min(if q.before.is_some() && q.feed {
        FEED_LIMIT_MAX
    } else {
        500
    });
    let half = ((limit + 1) / 2).max(1);
    let base = |text: &'static str| {
        sqlx::query_as::<_, (String, String, i64, Option<String>, bool)>(text).bind(id)
    };
    let lane = q.lane.map(|l| match l {
        FeedLane::Chat => &s.lane_human,
        FeedLane::Work => &s.lane_work,
    });
    let (t_around, t_before, t_since, t_latest) = match lane {
        Some(l) => (
            &l.thread_around,
            &l.thread_before,
            &l.thread_since,
            &l.thread_latest,
        ),
        None => (
            &s.thread_around,
            &s.thread_before,
            &s.thread_since,
            &s.thread_latest,
        ),
    };
    // 스레드 쪽은 머리 글의 집계가 스레드 전체를 읽는다 — 읽기 풀을 다 쥐지 못하게 자리를 잡고 읽는다([`super::read_gate`]).
    let fetched = if let Some(t) = q.thread.as_deref() {
        let mut conn = super::read_gate::conn(pool).await?;
        if let Some(a) = q.around {
            base(t_around)
                .bind(t)
                .bind(a)
                .bind(half)
                .fetch_all(&mut *conn)
                .await
        } else if let Some(b) = q.before {
            base(t_before)
                .bind(t)
                .bind(b)
                .bind(limit)
                .fetch_all(&mut *conn)
                .await
        } else if let Some(n) = q.since.filter(|n| *n > 0) {
            base(t_since)
                .bind(t)
                .bind(n)
                .bind(limit)
                .fetch_all(&mut *conn)
                .await
        } else {
            base(t_latest)
                .bind(t)
                .bind(limit)
                .fetch_all(&mut *conn)
                .await
        }
    } else if let Some(a) = q.around {
        base(&s.around).bind(a).bind(half).fetch_all(pool).await
    } else if let Some(b) = q.before {
        base(if q.feed { &s.before_feed } else { &s.before })
            .bind(b)
            .bind(limit)
            .fetch_all(pool)
            .await
    } else if let Some(n) = q.since.filter(|n| *n > 0) {
        base(&s.since).bind(n).bind(limit).fetch_all(pool).await
    } else {
        base(&s.latest).bind(limit).fetch_all(pool).await
    };
    let mut rows: Vec<Row> = match fetched {
        Ok(r) => r
            .into_iter()
            .map(|(body, id, seq, thread_root_id, is_root)| Row {
                body,
                id,
                seq,
                thread_root_id,
                is_root,
            })
            .collect(),
        Err(e) => return Err(e),
    };
    // 연결은 진행률 붙이기 동안만 쥔다 — 읽기 풀은 작아서(outbox 리스너가 하나를 쥔다) 쥔 채 뒤의 hasMore 를 풀에 물으면 서로 기다린다.
    {
        let mut conn = pool.acquire().await?;
        attach_plan_progress(&mut conn, &mut rows, with_undisposed).await?;
    }
    // CL-9 N4·N5 — 작업 로그 피드는 글마다 어느 일의 글인지 붙인다(`message.work_id`).
    if let (Some(l), Some(t)) = (lane, q.thread.as_deref())
        && l.work_of
    {
        attach_work_of(pool, t, &mut rows).await?;
    }
    // R5 카드 B(Q1): 모든 행에 출처 도장·서버 투영을 붙인다 — 읽을 때만, 저장하지 않는다.
    for r in rows.iter_mut() {
        super::card_ui::attach(&mut r.body);
    }
    // 체크 목록 ✓ 상태(`uiState`) — 스위치가 켜져 있을 때만. Checklist 가 든 행만 DB 를 묻는다.
    if super::ui_check::switch_on() {
        let mut conn = pool.acquire().await?;
        for r in rows.iter_mut() {
            super::ui_check::attach(&mut conn, &mut r.body).await;
        }
    }

    Ok(rows)
}

/// 채널 최신 목록의 행 JSON 글자들 — 미처분 수 스위치를 인자로 받는다(DB 시험이 쓴다).
pub async fn latest_rows_with(
    pool: &PgPool,
    channel: &str,
    with_undisposed: bool,
) -> Result<Vec<String>, sqlx::Error> {
    Ok(
        fetch_rows_with(pool, channel, &Query::default(), with_undisposed)
            .await?
            .into_iter()
            .map(|r| r.body)
            .collect(),
    )
}

/// MCP `message.read` — TS `listMessages(pool, channelId, { since, limit, threadRootId })` 의 행 JSON 글자들(가시성은 부른 쪽이 본다).
/// `turn` 이 있으면 (나, 턴 id) — 그 턴이 이 채널(스레드)에 쓴 글만 since 뒤로 읽는다([`turn_scoped`]).
pub async fn rows_for_mcp(
    pool: &PgPool,
    channel: &str,
    since: Option<i64>,
    limit: Option<i64>,
    thread: Option<String>,
    turn: Option<(&str, &str)>,
    filter: &ListFilter,
) -> Result<Vec<String>, sqlx::Error> {
    if let Some((me, turn_id)) = turn {
        return turn_rows(pool, channel, since, limit, thread.as_deref(), me, turn_id).await;
    }
    if !filter.is_empty() {
        return filtered_rows(pool, channel, since, limit, thread.as_deref(), filter).await;
    }
    let q = Query {
        since,
        limit,
        thread,
        ..Query::default()
    };
    Ok(fetch_rows(pool, channel, &q)
        .await?
        .into_iter()
        .map(|r| r.body)
        .collect())
}

/// CL-9 N4 — 스레드 한 피드의 최신 쪽 행 JSON 글자들(REST `?thread=&lane=` 과 같은 길, 가시성은 부른 쪽이 본다). DB 시험이 쓴다.
pub async fn thread_feed_rows(
    pool: &PgPool,
    channel: &str,
    thread: &str,
    lane: FeedLane,
) -> Result<Vec<String>, sqlx::Error> {
    let q = Query {
        thread: Some(thread.to_string()),
        lane: Some(lane),
        ..Query::default()
    };
    Ok(fetch_rows(pool, channel, &q)
        .await?
        .into_iter()
        .map(|r| r.body)
        .collect())
}

/// [`rows_for_mcp`] 의 턴 갈래 — 진행률·카드 투영은 붙이지 않는다(러너는 작성자·seq·kind·`meta.turnId` 만 본다).
async fn turn_rows(
    pool: &PgPool,
    channel: &str,
    since: Option<i64>,
    limit: Option<i64>,
    thread: Option<&str>,
    me: &str,
    turn_id: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let s = sql();
    let since = since.unwrap_or(0);
    let limit = limit.unwrap_or(200).min(500);
    let q = |text: &'static str| {
        sqlx::query_as::<_, (String, String, i64, Option<String>, bool)>(text).bind(channel)
    };
    let rows = match thread {
        Some(t) => {
            let mut conn = super::read_gate::conn(pool).await?;
            q(&s.thread_since_turn)
                .bind(t)
                .bind(since)
                .bind(limit)
                .bind(me)
                .bind(turn_id)
                .fetch_all(&mut *conn)
                .await?
        }
        None => {
            q(&s.since_turn)
                .bind(since)
                .bind(limit)
                .bind(me)
                .bind(turn_id)
                .fetch_all(pool)
                .await?
        }
    };
    Ok(rows.into_iter().map(|r| r.0).collect())
}

/// [`rows_for_mcp`] 의 거르기 갈래 — 옛 since 갈래(지운 머리 처리·쪽 크기 기본 200·상한 500)를 그대로 따르고 조건만 더한다.
/// 진행률·카드 투영은 붙이지 않는다([`turn_rows`] 와 같다).
async fn filtered_rows(
    pool: &PgPool,
    channel: &str,
    since: Option<i64>,
    limit: Option<i64>,
    thread: Option<&str>,
    filter: &ListFilter,
) -> Result<Vec<String>, sqlx::Error> {
    let s = sql();
    let since = since.unwrap_or(0);
    let limit = limit.unwrap_or(200).min(500);
    let param = filter.to_param(thread);
    let q = |text: &'static str| {
        sqlx::query_as::<_, (String, String, i64, Option<String>, bool)>(text).bind(channel)
    };
    let rows = match thread {
        Some(t) => {
            let mut conn = super::read_gate::conn(pool).await?;
            q(&s.thread_since_filtered)
                .bind(t)
                .bind(since)
                .bind(limit)
                .bind(&param)
                .fetch_all(&mut *conn)
                .await?
        }
        None => {
            q(&s.since_filtered)
                .bind(since)
                .bind(limit)
                .bind(&param)
                .fetch_all(pool)
                .await?
        }
    };
    Ok(rows.into_iter().map(|r| r.0).collect())
}

pub async fn list_messages(
    State(pool): State<Arc<PgPool>>,
    RequireAccount(me, _): RequireAccount,
    Path(id): Path<String>,
    RawQuery(raw): RawQuery,
) -> Response {
    if !is_uuid(&id) {
        return json_err(
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "id: invalid uuid",
        );
    }
    let q = match parse_query(raw.as_deref()) {
        Ok(q) => q,
        Err(m) => return json_err(StatusCode::BAD_REQUEST, "invalid_request", m),
    };
    let s = sql();
    let pool = pool.as_ref();
    let visible: Option<bool> = match sqlx::query_scalar(s.visible.as_str())
        .bind(&me.id)
        .bind(&id)
        .fetch_optional(pool)
        .await
    {
        Ok(v) => v,
        Err(e) => return internal(e),
    };
    if visible == Some(false) {
        return json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "not a member of this dm channel",
        );
    }

    let mut rows = match fetch_rows(pool, &id, &q).await {
        Ok(r) => r,
        Err(e) => return internal(e),
    };
    // 채널 본문 줄에만 — 스레드 창은 기록을 직접 그리고, MCP 읽기는 이 칸을 쓰지 않는다.
    if q.thread.is_none()
        && let Err(e) = attach_work_log(pool, &mut rows).await
    {
        return internal(e);
    }

    // hasMore — 스레드는 그 스레드 답글로만(since·around 면 false), 채널은 첫 행 seq 로(피드면 본문에 설 줄로).
    let has_more = if let Some(t) = q.thread.as_deref() {
        // TS `m.threadRootId === q.thread` — 글자 그대로 비교한다(대문자 uuid 면 맞는 답글이 없다).
        let oldest = rows.iter().find(|r| r.thread_root_id.as_deref() == Some(t));
        match oldest {
            Some(r) if q.since.is_none() && q.around.is_none() => {
                let text = match q.lane {
                    Some(FeedLane::Chat) => &s.lane_human.has_older_thread,
                    Some(FeedLane::Work) => &s.lane_work.has_older_thread,
                    None => &s.has_older_thread,
                };
                exists(pool, text, (id.as_str(), Some(t), r.seq)).await
            }
            _ => Ok(false),
        }
    } else if let Some(first) = rows.first() {
        let text = if q.feed {
            &s.has_older_feed
        } else {
            &s.has_older_channel
        };
        exists(pool, text, (id.as_str(), None, first.seq)).await
    } else {
        Ok(false)
    };
    let has_more = match has_more {
        Ok(b) => b,
        Err(e) => return internal(e),
    };

    let mut out = String::with_capacity(rows.iter().map(|r| r.body.len() + 1).sum::<usize>() + 32);
    out.push_str("{\"messages\":[");
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&r.body);
    }
    out.push_str("],\"hasMore\":");
    out.push_str(if has_more { "true" } else { "false" });
    out.push('}');
    json_ok(out)
}

/// 코어 라우터에 합칠 줄 — `msg_read.rs` 와 같은 길(인증은 `route_layer`, CORS 는 `layer`).
pub fn routes(
    pool: PgPool,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<PgPool>>::new()
        .get("/channels/{id}/messages", list_messages)
        .map(|r| {
            r.route_layer(axum::middleware::from_fn_with_state(
                auth,
                crate::auth::layer,
            ))
            .layer(axum::middleware::from_fn_with_state(
                cors,
                crate::cors::layer,
            ))
        })
        .finish();
    crate::route_table::Routes {
        router: t.router.with_state(Arc::new(pool)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 턴 갈래는 since 갈래에 「나·그 턴」 조건만 더한 것이다 — 스레드 문장은 머리·답 두 곳, 채널 문장은 한 곳.
    #[test]
    fn turn_scoped_since_adds_author_and_turn() {
        let s = sql();
        let cond =
            |n: &str, t: &str| format!("m.author_id = {n}::uuid and m.meta->>'turnId' = {t} and");
        assert_eq!(s.thread_since_turn.matches(&cond("$5", "$6")).count(), 2);
        assert_eq!(s.since_turn.matches(&cond("$4", "$5")).count(), 1);
        assert_eq!(
            s.thread_since_turn
                .replace(&format!(" {}", cond("$5", "$6")), ""),
            s.thread_since
        );
        assert_eq!(
            s.since_turn.replace(&format!(" {}", cond("$4", "$5")), ""),
            s.since
        );
    }

    /// 거르기 갈래는 since 갈래에 [`FILTER_COND`] 만 더한 것이다 — 스레드 문장은 머리·답 두 곳, 채널 문장은 한 곳.
    #[test]
    fn filter_scoped_since_adds_only_the_condition() {
        let s = sql();
        let cond = |p: &str| FILTER_COND.replace("{p}", p);
        assert_eq!(s.thread_since_filtered.matches(&cond("$5")).count(), 2);
        assert_eq!(s.since_filtered.matches(&cond("$4")).count(), 1);
        assert_eq!(
            s.thread_since_filtered
                .replace(&format!(" {}", cond("$5")), ""),
            s.thread_since
        );
        assert_eq!(
            s.since_filtered.replace(&format!(" {}", cond("$4")), ""),
            s.since
        );
    }

    #[test]
    fn list_filter_param_skips_empty_fields() {
        assert!(ListFilter::default().is_empty());
        let f = ListFilter {
            author_kind: Some("human".into()),
            lanes: Some(vec!["human".into(), "unset".into()]),
            ..ListFilter::default()
        };
        assert!(!f.is_empty());
        assert_eq!(
            f.to_param(None),
            json!({"authorKind": "human", "lanes": ["human", "unset"]})
        );
        let step = ListFilter {
            plan_step: Some("s24".into()),
            ..ListFilter::default()
        };
        assert_eq!(
            step.to_param(Some("r")),
            json!({"planStepId": "s24", "root": "r"})
        );
    }

    #[test]
    fn golden_sql_loads() {
        let s = sql();
        assert!(s.latest.contains("order by m.seq desc limit $2"));
        assert!(s.thread_around.contains("m.thread_root_id = $2::uuid"));
        assert!(s.has_older_feed.contains("m.seq < $2"));
        assert!(s.plans.contains("thread_plan"));
        assert!(s.children.contains("false as viewer_visible"));
        // 여러 계획을 한 번에 읽는 두 문장은 문서가 아니라 요약 칸을 읽는다.
        assert!(s.plans.contains("channel_id, digest as doc, rev"));
        assert!(s.children.contains(" p.digest as doc,") && !s.children.contains("p.doc"));
    }

    #[test]
    fn number_like_js() {
        assert_eq!(js_number(""), 0.0);
        assert_eq!(js_number(" 5 "), 5.0);
        assert_eq!(js_number("0x10"), 16.0);
        assert_eq!(js_number("1e2"), 100.0);
        assert_eq!(js_number("5.0"), 5.0);
        assert!(js_number("5a").is_nan());
        assert!(js_number("inf").is_nan());
        assert!(js_number("--1").is_nan());
        assert!(js_number(".").is_nan());
        assert_eq!(js_number(".5"), 0.5);
        assert_eq!(js_number("Infinity"), f64::INFINITY);
    }

    #[test]
    fn query_rules() {
        assert_eq!(parse_query(None), Ok(Query::default()));
        assert_eq!(parse_query(Some("since=")).unwrap().since, Some(0));
        assert_eq!(parse_query(Some("limit=500")).unwrap().limit, Some(500));
        assert!(parse_query(Some("limit=0")).is_err());
        assert!(parse_query(Some("limit=501")).is_err());
        assert!(parse_query(Some("since=-1")).is_err());
        assert!(parse_query(Some("since=1.5")).is_err());
        assert!(parse_query(Some("since=1&before=2")).is_err());
        assert!(parse_query(Some("since=1&since=2")).is_err());
        assert!(parse_query(Some("feed=1")).is_err());
        assert!(
            parse_query(Some(
                "feed=1&before=3&thread=0f8fad5b-d9cb-469f-a165-70867728950e"
            ))
            .is_err()
        );
        assert!(parse_query(Some("feed=true&before=3")).is_err());
        assert!(parse_query(Some("feed=1&before=3")).unwrap().feed);
        assert!(parse_query(Some("thread=nope")).is_err());
        assert_eq!(parse_query(Some("x=1&limit=3")).unwrap().limit, Some(3));
        let t = "thread=0f8fad5b-d9cb-469f-a165-70867728950e";
        assert_eq!(
            parse_query(Some(&format!("{t}&lane=human"))).unwrap().lane,
            Some(FeedLane::Chat)
        );
        assert_eq!(
            parse_query(Some(&format!("{t}&lane=work&before=9")))
                .unwrap()
                .lane,
            Some(FeedLane::Work)
        );
        assert!(parse_query(Some(&format!("{t}&lane=unset"))).is_err());
        assert!(parse_query(Some("lane=human")).is_err());
    }

    /// 두 피드 문장은 옛 스레드 갈래에 답글 칸 조건만 더한 것이다 — 갈래마다 답글을 고르는 자리 수만큼(머리는 그대로).
    #[test]
    fn lane_feeds_add_only_the_reply_condition() {
        let s = sql();
        for (l, cond) in [
            (&s.lane_human, "coalesce(m.lane, 'human') = 'human' and"),
            (&s.lane_work, "m.lane = 'work' and"),
        ] {
            for (old, new) in [
                (&s.thread_around, &l.thread_around),
                (&s.thread_before, &l.thread_before),
                (&s.thread_since, &l.thread_since),
                (&s.thread_latest, &l.thread_latest),
            ] {
                let n = new.matches(cond).count();
                assert!(n >= 1, "칸 조건이 없다");
                assert_eq!(new.replace(&format!(" {cond}"), ""), *old);
            }
        }
        assert!(
            s.lane_human
                .has_older_thread
                .contains("coalesce(lane, 'human') = 'human' and")
        );
        assert!(s.lane_work.has_older_thread.contains("lane = 'work' and"));
        assert!(s.lane_work.work_of && !s.lane_human.work_of);
    }

    #[test]
    fn put_key_never_duplicates_a_key() {
        let w = serde_json::json!({"id": "w1"});
        // 없으면 끝에 이어 붙여 다른 키의 차례를 둔다.
        let mut b = r#"{"id":"m1","body":"x"}"#.to_string();
        put_key(&mut b, "work", &w);
        assert_eq!(b, r#"{"id":"m1","body":"x","work":{"id":"w1"}}"#);
        // 이미 있으면 바꾼다 — 키가 둘이 되지 않는다.
        put_key(&mut b, "work", &Value::Null);
        let v: Value = serde_json::from_str(&b).unwrap();
        assert_eq!(v["work"], Value::Null);
        assert_eq!(b.matches("\"work\"").count(), 1, "{b}");
        // 빈 객체·객체가 아닌 본문.
        let mut e = "{}".to_string();
        put_key(&mut e, "work", &Value::Null);
        assert_eq!(e, r#"{"work":null}"#);
        let mut a = "[1]".to_string();
        put_key(&mut a, "work", &Value::Null);
        assert_eq!(a, "[1]");
    }

    fn step(id: &str, group: Option<&str>, state: &str, deps: &[&str]) -> Value {
        json!({"id": id, "groupId": group, "title": id, "state": state, "links": [], "dependsOn": deps})
    }

    #[test]
    fn progress_counts_like_ts() {
        let doc = json!({
            "goal": "g",
            "groups": [
                {"id": "g1", "title": "a", "dependsOn": []},
                {"id": "g2", "title": "b", "dependsOn": ["g1"]},
                {"id": "g3", "title": "linked", "linkedRootId": "c1", "dependsOn": []},
                {"id": "g4", "title": "hidden", "linkedRootId": "c2", "dependsOn": []},
                {"id": "g5", "title": "empty", "dependsOn": []}
            ],
            "steps": [
                step("s1", Some("g1"), "done", &[]),
                step("s2", Some("g1"), "active", &[]),
                step("s3", Some("g2"), "pending", &[]),
                step("s4", None, "pending", &["g5"]),
                step("s5", None, "blocked", &[]),
                step("s6", None, "pending", &[])
            ]
        });
        let mut m = HashMap::new();
        m.insert(
            "c1".to_string(),
            Linked::Shown(Progress {
                done: 2,
                total: 2,
                ..Default::default()
            }),
        );
        m.insert("c2".to_string(), Linked::Hidden);
        // s1 done · s2 active · s3 waiting(g1 덜 끝남) · s4 waiting(빈 그룹은 끝난 게 아님) · s5 blocked · s6 ready · g3 done · g4 hidden
        assert_eq!(
            plan_progress(&doc, &m),
            Progress {
                done: 2,
                total: 8,
                active: 1,
                blocked: 1,
                waiting: 2
            }
        );
        // 맵에 없는 연결 그룹은 total 0 으로 읽힌다 → ready.
        assert_eq!(
            plan_progress(&doc, &HashMap::new()),
            Progress {
                done: 1,
                total: 8,
                active: 1,
                blocked: 1,
                waiting: 2
            }
        );
        assert_eq!(linked_roots(&doc), vec!["c1".to_string(), "c2".to_string()]);
    }

    #[test]
    fn progress_value_adds_undisposed_only_when_read() {
        let p = Progress {
            done: 1,
            total: 3,
            active: 2,
            ..Default::default()
        };
        // 읽지 않았으면 전과 같은 글자다 — 키가 없다.
        assert_eq!(
            progress_value(&p, 7, "t", None),
            json!({"done": 1, "total": 3, "active": 2, "blocked": 0, "waiting": 0, "rev": 7, "updatedAt": "t"})
        );
        // 읽었으면 0 도 싣는다 — 「없다」와 「모른다」가 갈린다.
        assert_eq!(progress_value(&p, 7, "t", Some(0))["undisposed"], 0);
        assert_eq!(progress_value(&p, 7, "t", Some(2))["undisposed"], 2);
    }

    #[test]
    fn progress_survives_cycles() {
        let doc = json!({"goal": "", "groups": [], "steps": [
            step("s1", None, "pending", &["s2"]),
            step("s2", None, "pending", &["s1"])
        ]});
        assert_eq!(
            plan_progress(&doc, &HashMap::new()),
            Progress {
                done: 0,
                total: 2,
                active: 0,
                blocked: 0,
                waiting: 2
            }
        );
    }
}
