//! 인박스 「오늘」 읽기(S5.2 P2b) — TS `routes/inboxTodayRoutes.ts` 의 `GET /inbox/today/open`·`/done` 과
//! `services/inboxToday.ts`(`openVersion`·`listTodayOpen`·`doneVersion`·`listTodayDone`·커서)를 옮긴다. `PUT /inbox/today/seen`
//! (`markSeen`) 은 쓰기 바탕(P3) 위에서 옮긴다 — 쓰기 풀이 있을 때만 마운트된다(`routes::MOVED_WRITE`).
//!
//! **「내 것만」.** 계정은 언제나 부른 사람(`RequireAccount`)이다 — 질의·몸통으로 받지 않는다. 가시성 술어(`channelVisibleSql`)와
//! 시스템 글 본문(`displayBodySql`)은 TS 가 정본이고, 여기선 `golden/sql_fragments.json` 을 읽어 쓴다. 그 파일이 TS 출력과 같은지는
//! `packages/server/test/rustSqlFragments.test.ts` 가 본다 — TS 쪽 술어가 바뀌면 그 시험이 먼저 빨개진다.
//!
//! **버전 태그·ETag.** `/open` 은 조회를 한 번만 하고 답의 지문을 태그로 쓴다(맞으면 몸통 없이 304). `/done` 은 본문 전에 TS 와
//! 같은 문장으로 태그를 구하고, `If-None-Match` 가 맞으면 본문 질의 없이 304 를 낸다. ETag 는 TS 와 같은 식(`sha256(accountId ‖ 0 ‖ version)` 의 base64url 앞 32자, 따옴표 포함)이라 두 구현 사이에서도 맞는다
//! (태그 재료의 `::text` 시각은 DB 세션 시간대를 따른다 — `/dms` 와 같은 「앞단 배포 전 시간대 확인」 항목).
//!
//! 닿는 메모리 상태: 없다(`inboxToday.ts` 의 `Map`·`Set` 은 한 요청 안의 지역 변수).
use crate::auth::RequireAccount;
use crate::directory::{internal, json_err};
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::sync::OnceLock;

pub const TODAY_OPEN_MAX: usize = 200;
pub const TODAY_DONE_MAX: i64 = 50;
const TEXT_MAX: &str = "500";

struct Frags {
    vis: String,
    body: String,
}

fn frags() -> &'static Frags {
    static F: OnceLock<Frags> = OnceLock::new();
    F.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        Frags {
            vis: v["channel_visible_c_p1uuid"]
                .as_str()
                .expect("vis")
                .to_string(),
            body: v["display_body_m"].as_str().expect("body").to_string(),
        }
    })
}

/// TS `etagFor`.
pub fn etag_for(account_id: &str, version: &str) -> String {
    let mut h = Sha256::new();
    h.update(account_id.as_bytes());
    h.update([0u8]);
    h.update(version.as_bytes());
    let mut s = b64url(&h.finalize());
    s.truncate(32);
    format!("\"{s}\"")
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// 덧붙임 없는 base64url(Node `toString('base64url')`).
pub fn b64url(b: &[u8]) -> String {
    let mut o = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..=c.len() {
            o.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    o
}

/// Node `Buffer.from(s, 'base64url')` 와 같게 두 알파벳(`+/`·`-_`)을 다 받고 `=` 는 버린다. 그 밖의 글자가 있으면 `None`
/// (Node 는 건너뛰지만, 그런 커서는 이 서버가 낸 적이 없어 어차피 400 `bad_cursor` 로 떨어진다).
pub fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    let mut acc = 0u32;
    let mut bits = 0;
    let mut out = vec![];
    for c in s.bytes().filter(|c| *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// TS `notModified` — 응답에 etag·cache-control 을 달고, `If-None-Match` 의 쉼표 목록에 같은 태그가 있으면 참.
fn not_modified(req: &HeaderMap, etag: &str) -> bool {
    req.get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|inm| {
            // 압축하는 중간 프록시는 태그를 약한 것(`W/"…"`)으로 바꾼다 — `If-None-Match` 는 약한 비교다(RFC 9110 13.1.2).
            inm.split(',')
                .map(str::trim)
                .any(|t| t.strip_prefix("W/").unwrap_or(t) == etag)
        })
}

fn with_tag(mut r: Response, etag: &str) -> Response {
    if let Ok(v) = HeaderValue::from_str(etag) {
        r.headers_mut().insert(header::ETAG, v);
    }
    r.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    r
}

fn ok_json(v: &Value) -> Response {
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
        v.to_string(),
    )
        .into_response()
}

// ── 열린 것 ───────────────────────────────────────────────────────────

/// 「내 차례」에서 막힘(실패 글·stuck 스레드)을 거르는 나이(Postgres interval). 막힘에는 닫을 상태 칸이 없어
/// 목록에서만 뺀다(소유자 결정 2026-12-02). 선택 카드는 같은 나이에 sweep 이 닫고(`loops::permission_expire`),
/// 여기서도 같은 나이로 거른다 — sweep 이 돌기 전·밀린 사이에도 목록이 같은 답을 낸다.
pub const BLOCKED_STALE_AFTER: &str = crate::loops::permission_expire::ASK_STALE_AFTER;

/// 「못 한 일」의 만료된 허락(`lapsed`) — 허락을 기다리다 시한이 지나 닫혔고 그 뒤로 일이 이어지지 않은 것. 에이전트가 끝났다고 보고하거나, 사람이
/// 그 스레드에 쓰거나, 그 에이전트가 다시 청하거나, 스레드가 돌거나 끝나면 빠진다. 에이전트의 보통 글로는 빠지지 않는다(만료를 알리는 글이
/// 그 줄을 지우지 않게).
///
/// 열린 것의 재료 — `$1` 계정(uuid), `$2` 사람인가. `counts` 면 진행·대기 스레드 수를 세는 줄까지 낸다.
///
/// 계정의 인박스를 `message` 와 **통째로 잇지 않는다**(글이 쌓일수록 느려지고, 앱이 30초마다 부른다). 필요한 것만 짚는다:
/// - `r`: 물음·실패 글은 어차피 [`BLOCKED_STALE_AFTER`]·`ASK_STALE_AFTER` 안의 것만 목록에 선다. 그래서 인박스가 아니라 **그 두 kind 만 담은
///   부분 색인**(`message_ask_failure_created_idx`)에서 나이로 출발하고, 내 인박스에 든 글인지는 뒤에 본다 — 인박스에서 출발하면 최근 글을
///   전부 하나씩 읽고 거의 다 버린다. kind 목록과 `deleted_at is null` 은 색인의 술어와 같아야 플래너가 고른다(두 자리를 함께 고친다).
/// - `fails`: 실패 글 **바로 뒤부터** 차례(`seq`)대로 읽다가 풀어 준 글을 만나면 멈춘다. 뿌리와 답글을 `or` 로 묶으면 `seq` 가 색인 조건이 되지
///   못해 실패 글마다 그 스레드의 글을 전부 읽는다. 같은 스레드·같은 쓴 이의 글이 `r` 에 더 뒤로 있으면 앞 실패는 이미 풀린 것이라
///   마지막 줄만 본다(취소한 실패·물음도 푼다 — 전부터의 판정이다).
/// - `cand`: 인박스가 아니라 `thread_status` 에서 출발한다 — 막힌 스레드, 목록에 선 줄의 끝난 스레드(`staleHint`), (`counts` 면)
///   진행·대기 스레드. 그중 이 계정이 볼 수 있는 인박스 글이 든 것만 `st` 다 — 스레드의 뒤쪽 글부터 보다가 하나 찾으면 멈춘다
///   (`known` 은 목록에 선 물음·실패 글의 스레드라 이미 그렇다 — 다시 뒤지지 않는다).
fn open_ctes(counts: bool) -> String {
    let vis = &frags().vis;
    let ask_age = crate::loops::permission_expire::ASK_STALE_AFTER;
    let denial_age = crate::loops::permission_expire::MERGE_DENIAL_ASK_STALE_AFTER;
    let blocked_age = BLOCKED_STALE_AFTER;
    let counted = if counts {
        "or ts.status in ('running', 'received', 'waiting', 'my-turn')"
    } else {
        ""
    };
    format!(
        "with r as materialized (
    select m.id, coalesce(m.thread_root_id, m.id) as root, m.channel_id, m.author_id,
           m.created_at, m.seq, m.meta
      from message m join channel c on c.id = m.channel_id
     where m.deleted_at is null and (m.meta->>'kind') in ('ask', 'failure')
       and m.created_at > now() - greatest(interval '{ask_age}', interval '{denial_age}', interval '{blocked_age}')
       and exists (select 1 from inbox i where i.message_id = m.id and i.account_id = $1::uuid)
       and {vis}
  ),
  asks as (
    select r.* from r
     where r.meta->>'kind' = 'ask'
       and r.meta->'ask'->>'answeredWith' is null
       and r.meta->'ask'->>'closedAt' is null
       and r.meta->'ask'->>'mirrorOf' is null
       and not (r.meta ? 'permissionRequest')
       and r.created_at > now() - case when r.meta ? 'mergeDenial' then interval '{denial_age}' else interval '{ask_age}' end
       and ((r.meta->'ask'->'to'->>'kind' = 'human' and $2::boolean)
         or (r.meta->'ask'->'to'->>'kind' = 'account' and r.meta->'ask'->'to'->>'accountId' = $1::text))
  ), fails as (
    select r.* from (select distinct on (root, author_id) * from r order by root, author_id, seq desc) r
     where $2::boolean and r.meta->>'kind' = 'failure'
       and r.meta->'failure'->>'code' is distinct from 'canceled'
       and r.created_at > now() - interval '{blocked_age}'
       and not exists (
         select 1 from message x
          where x.id = r.root and x.deleted_at is null and x.seq > r.seq
            and (x.kind in ('progress', 'wake') or x.meta->>'kind' = 'report' or x.author_id = r.author_id)
            and not (x.kind = 'progress' and (x.meta ? 'quietLine' or x.meta ? 'stuckResolved')))
       and (select x.seq from message x
             where x.thread_root_id = r.root and x.deleted_at is null and x.seq > r.seq
               and (x.kind in ('progress', 'wake') or x.meta->>'kind' = 'report' or x.author_id = r.author_id)
               and not (x.kind = 'progress' and (x.meta ? 'quietLine' or x.meta ? 'stuckResolved'))
             order by x.seq limit 1) is null
  ), perms as (
    select pr.id, pr.card_message_id, pr.thread_root_id, pr.channel_id, pr.agent_id, pr.kind, pr.target, pr.reason, pr.created_at
      from permission_request pr
      join agent_config ac on ac.account_id = pr.agent_id
      join channel c on c.id = pr.channel_id
     where ac.owner_account_id = $1::uuid and pr.status = 'pending' and pr.expires_at > now()
       and {vis}
  ), lapsed_at as (
    select pr.id, pr.card_message_id, pr.thread_root_id, pr.channel_id, pr.agent_id, pr.kind, pr.target, pr.reason, pr.expires_at
      from permission_request pr
      join agent_config ac on ac.account_id = pr.agent_id
      join channel c on c.id = pr.channel_id
     where ac.owner_account_id = $1::uuid and pr.status = 'expired' and pr.card_message_id is not null
       and pr.expires_at > now() - interval '{blocked_age}'
       and {vis}
  ), lapsed as (
    select l.* from (
      select * from lapsed_at
      union all
      select a.id, w.id, w.thread_root_id, a.channel_id, a.agent_id, a.kind, a.target, a.reason, a.expires_at
        from lapsed_at a join message w on w.meta->'ask'->>'mirrorOf' = a.card_message_id::text
       where w.meta->'permissionMirror'->>'sameRequest' = 'true' and w.author_id = a.agent_id
         and w.channel_id = a.channel_id and w.thread_root_id is not null and w.deleted_at is null
    ) l
     where (l.expires_at < now() - interval '1 hour'
         or (exists (select 1 from wake k where k.message_id = l.card_message_id and k.account_id = l.agent_id)
           and not exists (select 1 from wake k where k.message_id = l.card_message_id and k.account_id = l.agent_id
                             and k.state in ('pending', 'delivered'))))
       and not exists (
         select 1 from permission_request n
          where n.agent_id = l.agent_id and n.thread_root_id = l.thread_root_id
            and n.id <> l.id and n.created_at >= l.expires_at - interval '1 day')
       and not exists (
         select 1 from message x join account xa on xa.id = x.author_id
          where x.thread_root_id = l.thread_root_id and x.deleted_at is null and x.created_at > l.expires_at
            and (xa.kind = 'human' or (x.author_id = l.agent_id and (x.meta->>'kind' = 'report'
                  or x.meta->'permissionMirror'->>'sameRequest' = 'true'))))
       and not exists (
         select 1 from thread_status ts
          where ts.root_id = l.thread_root_id and ts.status in ('done', 'running', 'received'))
       and l.thread_root_id not in (select root from fails)
  ), known as materialized (
    select root from asks union select root from fails
  ), cand as materialized (
    select ts.root_id, ts.status, ts.reason, ts.updated_at, ts.root_id in (select root from known) as known from thread_status ts
     where (ts.status = 'stuck' and ts.updated_at > now() - interval '{blocked_age}') {counted}
    union all
    select ts.root_id, ts.status, ts.reason, ts.updated_at, ts.root_id in (select root from known) from thread_status ts
     where ts.status = 'done'
       and ts.root_id in (select root from known union select thread_root_id from perms)
  ), seen_roots as (
    select cand.root_id from cand
     where not cand.known
       and ((select m.seq from message m join channel c on c.id = m.channel_id
              where m.thread_root_id = cand.root_id and m.deleted_at is null and {vis}
                and exists (select 1 from inbox i where i.message_id = m.id and i.account_id = $1::uuid)
              order by m.seq desc limit 1) is not null
         or exists (select 1 from message m join channel c on c.id = m.channel_id
                     where m.id = cand.root_id and m.deleted_at is null and {vis}
                       and exists (select 1 from inbox i where i.message_id = m.id and i.account_id = $1::uuid)))
  ), st as (
    select cand.* from cand where cand.known or cand.root_id in (select root_id from seen_roots)
  )"
    )
}

/// 실패 글 `f` 뒤에 **보는 사람 자신**(`$1`)이 그 스레드에서 그 에이전트를 불렀다가 호출 범위에 막힌 마지막 때(없으면 null).
/// 막힌 부름은 에이전트를 깨우지 않아 실패 줄이 그대로 남는다 — 화면이 「부르지 못했다」를 그릴 근거다. 남의 막힌 부름은 싣지 않는다.
const DENIED_AT: &str = concat!(
    "select ",
    crate::iso!("max(d.created_at)"),
    " from message d join account fa on fa.id = f.author_id \
      where d.thread_root_id = f.root and d.seq > f.seq and d.author_id = $1::uuid and d.deleted_at is null \
        and jsonb_typeof(d.meta->'mentionDenied') = 'array' and d.meta->'mentionDenied' ? fa.handle"
);

/// 행마다 JS 가 `Date` 로 읽어 쓰는 값(밀리초로 버림)을 SQL 에서 미리 낸다: ISO 글자·epoch 밀리초·UTC 날짜 차.
/// 시험이 실행 계획을 보려고 `pub`.
pub fn open_rows_sql(counts: bool) -> &'static str {
    static ITEMS: OnceLock<String> = OnceLock::new();
    static WITH_COUNTS: OnceLock<String> = OnceLock::new();
    let cell = if counts { &WITH_COUNTS } else { &ITEMS };
    cell.get_or_init(|| {
        let body = &frags().body;
        format!(
            "{ctes}, rows as (
       select 'ask' as k, a.id, a.root, a.channel_id, a.author_id, a.created_at, a.meta,
              left(coalesce(nullif(a.meta->'ask'->>'prompt', ''), {body}), {TEXT_MAX}) as text,
              null::text as status, null::text as reason, null::uuid as perm_id
         from asks a join message m on m.id = a.id
       union all
       select 'fail', f.id, f.root, f.channel_id, f.author_id, f.created_at, f.meta,
              left(coalesce(nullif(f.meta->'failure'->>'reason', ''), nullif(f.meta->'failure'->>'what', ''), {body}), {TEXT_MAX}),
              null, ({DENIED_AT}), null
         from fails f join message m on m.id = f.id
       union all
       select 'perm', p.card_message_id, p.thread_root_id, p.channel_id, p.agent_id, p.created_at, pm.meta,
              left(coalesce(case when p.kind in {kinds} then
                (select split_part(m.body, chr(10), 1) from message m where m.id = p.card_message_id) end, p.target), {TEXT_MAX}),
              p.kind, p.reason, p.id
         from perms p
         left join message pm on pm.id = p.card_message_id and pm.channel_id = p.channel_id and pm.deleted_at is null
       union all
       select 'lapsed', l.card_message_id, l.thread_root_id, l.channel_id, l.agent_id, l.expires_at, null,
              left(coalesce(case when l.kind in {kinds} then
                (select split_part(m.body, chr(10), 1) from message m where m.id = l.card_message_id) end, l.target), {TEXT_MAX}),
              l.kind, l.reason, l.id
         from lapsed l
       union all
       select 'st', null, s.root_id, m.channel_id, m.author_id, s.updated_at, null,
              left(coalesce(s.reason, ''), {TEXT_MAX}), s.status, null, null
         from st s join message m on m.id = s.root_id
     )
     select rows.k, rows.id::text, rows.root::text, rows.channel_id::text, rows.author_id::text,
            {iso} as created_iso,
            floor(extract(epoch from rows.created_at) * 1000)::bigint as created_ms,
            greatest(0, (now() at time zone 'utc')::date - (date_trunc('milliseconds', rows.created_at) at time zone 'utc')::date)::bigint as age_days,
            rows.meta::text, rows.text, rows.status, rows.reason, rows.perm_id::text
       from rows",
            ctes = open_ctes(counts),
            kinds = crate::owner_card_kinds!(),
            iso = crate::iso!("rows.created_at"),
        )
    })
}

type OpenRow = (
    String,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    String,
    i64,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// TS `String(x)` 의 흔한 꼴 — 글자·수·참거짓은 그대로, null 은 "null", 없으면 "undefined".
fn js_string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::Null) => "null".into(),
        Some(Value::String(s)) => s.clone(),
        Some(Value::Bool(b)) => b.to_string(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => "[object Object]".into(),
    }
}

/// `GET /inbox/today/open` 의 질의 `counts=0` — 진행·대기 스레드 수를 세지 않는다(답의 `counts` 가 null). 그 수를 그리지 않는
/// 화면이 부른다: 세는 일이 이 읽기의 절반이 넘는다. 그 밖의 값·없음은 전과 같이 센다(옛 앱).
fn wants_counts(raw: Option<&str>) -> bool {
    !crate::directory::form_pairs(raw.unwrap_or(""))
        .iter()
        .any(|(k, v)| k == "counts" && v == "0")
}

/// `GET /inbox/today/open`.
pub async fn open(
    State(pool): State<PgPool>,
    RequireAccount(me, _): RequireAccount,
    RawQuery(raw): RawQuery,
    headers: HeaderMap,
) -> Response {
    let counts = wants_counts(raw.as_deref());
    let body = match open_body(&pool, &me.id, me.kind == "human", counts).await {
        Ok(b) => b,
        Err(e) => return internal(e),
    };
    // 태그는 **답 자체**의 지문이다. 전에는 같은 무거운 조회로 서명을 먼저 구하고 본문을 또 읽었다 — 읽기가 두 배였고, 서명에
    // 없는 것(시스템 글에 풀어 쓴 이름 등)이 바뀌면 304 가 옛 답을 남겼다. 이제 조회는 한 번이고, 같으면 보내지만 않는다.
    let etag = etag_for(&me.id, &format!("open4|{body}"));
    if not_modified(&headers, &etag) {
        return with_tag(StatusCode::NOT_MODIFIED.into_response(), &etag);
    }
    with_tag(ok_json(&body), &etag)
}

/// 본문(태그 없이). 시험이 목록 거름을 실제 DB 로 보려고 `pub`.
pub async fn open_body(
    pool: &PgPool,
    account: &str,
    human: bool,
    counts: bool,
) -> Result<Value, sqlx::Error> {
    // TS `getSeenAt` — 밀리초 ISO 와 epoch 밀리초.
    // epoch 는 「카드만 봤고 목록 전체를 본 적은 없음」이다(마이그 273).
    let cursor: Option<(String, i64, String)> = sqlx::query_as(concat!(
        "select ",
        crate::iso!("seen_at"),
        ", floor(extract(epoch from seen_at) * 1000)::bigint, seen_cards::text from inbox_view_cursor where account_id = $1::uuid"
    ))
    .bind(account)
    .fetch_optional(pool)
    .await?;
    let cards: SeenCards = cursor
        .as_ref()
        .and_then(|c| serde_json::from_str(&c.2).ok())
        .unwrap_or_default();
    let seen = cursor.filter(|c| c.1 > 0).map(|c| (c.0, c.1));
    let mut conn = crate::core::read_gate::conn(pool).await?;
    let rows: Vec<OpenRow> = sqlx::query_as(open_rows_sql(counts))
        .bind(account)
        .bind(human)
        .fetch_all(&mut *conn)
        .await?;
    let going = going_threads(&mut conn, &rows).await;
    drop(conn);
    let mut body = build_open(&rows, seen.as_ref(), &cards, going.as_ref());
    if let Some(items) = body["items"].as_array_mut() {
        let mut conn = pool.acquire().await?;
        attach_threads(&mut conn, items).await?;
        attach_can_invoke(&mut conn, account, items).await?;
    }
    if !counts {
        body["counts"] = Value::Null;
    }
    Ok(body)
}

/// 스레드 제목(마이그 250)과 첫 글 앞부분 — 목록 읽기의 `threadTitle` 과 같은 모양이고, 제목이 없으면 `threadTitle` 칸이 없다.
/// 줄은 모두 보는 사람에게 보이는 채널의 것이고 머리 글은 그 줄과 **같은 채널**일 때만 읽는다. 지워진 머리는 둘 다 싣지 않는다.
async fn attach_threads(
    conn: &mut sqlx::PgConnection,
    items: &mut [Value],
) -> Result<(), sqlx::Error> {
    let mut roots: Vec<String> = items
        .iter()
        .filter_map(|i| i["threadRootId"].as_str().map(str::to_owned))
        .collect();
    for i in items.iter() {
        for t in i["alsoThreads"].as_array().into_iter().flatten() {
            roots.extend(t["threadRootId"].as_str().map(str::to_owned));
        }
    }
    roots.sort_unstable();
    roots.dedup();
    if roots.is_empty() {
        return Ok(());
    }
    type Head = (String, String, String, Option<String>, Option<String>);
    let got: Vec<Head> = sqlx::query_as(
        "select r.id::text, r.channel_id::text, left(r.body, 120), tt.agent_title, tt.manual_title \
           from message r left join thread_title tt on tt.thread_root_id = r.id \
          where r.id = any($1::uuid[]) and r.deleted_at is null",
    )
    .bind(&roots)
    .fetch_all(&mut *conn)
    .await?;
    let heads: std::collections::HashMap<String, Head> =
        got.into_iter().map(|h| (h.0.clone(), h)).collect();
    let put = |i: &mut Value, channel: &Value| {
        let Some((_, at, excerpt, agent, manual)) =
            i["threadRootId"].as_str().and_then(|r| heads.get(r))
        else {
            return;
        };
        if *channel != json!(at) {
            return;
        }
        i["threadExcerpt"] = json!(excerpt);
        if agent.is_some() || manual.is_some() {
            i["threadTitle"] = crate::core::thread_title::TitleRow {
                agent: agent.clone(),
                manual: manual.clone(),
            }
            .to_json();
        }
    };
    for i in items {
        let channel = i["channelId"].clone();
        put(i, &channel);
        for t in i
            .get_mut("alsoThreads")
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            put(t, &channel);
        }
    }
    Ok(())
}

/// 실패 줄마다 「보는 사람이 그 에이전트를 지금 부를 수 있나」(`canInvoke`) — 실제로 글을 올릴 때와 **같은 판정**
/// ([`crate::core::invoke_gate::may_invoke`])이고 답만 싣는다(범위·소유자·명단은 싣지 않는다). 쓴 이가 에이전트가 아니면 칸이 없다.
/// (에이전트, 채널)마다 한 번만 재고, 막힌 것만 스레드의 답글 허락을 더 본다.
async fn attach_can_invoke(
    conn: &mut sqlx::PgConnection,
    account: &str,
    items: &mut [Value],
) -> Result<(), sqlx::Error> {
    use crate::core::invoke_gate::{Ctx, Via, has_reply_grant, invoke_facts, may_invoke};
    let is_fail = |i: &Value| {
        i["kind"] == "blocked"
            && (i.get("failure").is_some() || i.get("lapsedPermission").is_some())
    };
    let mut agents: Vec<String> = items
        .iter()
        .filter(|i| is_fail(i))
        .filter_map(|i| i["authorId"].as_str().map(str::to_owned))
        .collect();
    agents.sort_unstable();
    agents.dedup();
    let facts = invoke_facts(conn, &agents).await?;
    let mut seen: std::collections::HashMap<(String, String), bool> =
        std::collections::HashMap::new();
    for i in items.iter_mut().filter(|i| is_fail(i)) {
        let (Some(agent), Some(channel), Some(root)) = (
            i["authorId"].as_str().map(str::to_owned),
            i["channelId"].as_str().map(str::to_owned),
            i["threadRootId"].as_str().map(str::to_owned),
        ) else {
            continue;
        };
        let Some(f) = facts.get(&agent) else { continue };
        let key = (agent, channel);
        let open = match seen.get(&key) {
            Some(v) => *v,
            None => {
                let ctx = Ctx {
                    caller_id: account,
                    channel_id: &key.1,
                    via: Via::Mention,
                    reply_grant_thread_id: None,
                };
                let v = may_invoke(conn, f, &ctx).await?;
                seen.insert(key.clone(), v);
                v
            }
        };
        let ok = open || (!f.off && has_reply_grant(conn, account, &key.0, &root).await?);
        i["canInvoke"] = json!(ok);
    }
    Ok(())
}

/// 권한 카드의 값 — 카드 글의 `meta.permissionRequest` 에서 파일 내용(미리 보기)만 뺀 것. 목록은 30초마다 읽히고,
/// 붙은 파일이 있는 카드는 스레드에서 정한다. 카드 글이 없으면(옛 요청·지워짐) `None`.
fn permission_card(meta: &Value) -> Option<(Value, Value)> {
    let mut pr = meta
        .get("permissionRequest")
        .filter(|v| v.is_object())?
        .clone();
    if let Some(files) = pr.get_mut("files").and_then(Value::as_array_mut) {
        for f in files.iter_mut().filter_map(Value::as_object_mut) {
            f.remove("preview");
        }
    }
    Some((pr, ask_options(meta)))
}

/// 카드의 선택지 — id·이름, 추천이면 `recommended: true`.
fn ask_options(meta: &Value) -> Value {
    let opts = meta.pointer("/ask/options").and_then(Value::as_array);
    Value::Array(
        opts.into_iter()
            .flatten()
            .map(|x| {
                let mut o =
                    json!({ "id": js_string(x.get("id")), "label": js_string(x.get("label")) });
                if x.get("recommended") == Some(&Value::Bool(true)) {
                    o["recommended"] = json!(true);
                }
                o
            })
            .collect(),
    )
}

/// 카드 글 id → 본 때(epoch 밀리초).
type SeenCards = std::collections::HashMap<String, i64>;

/// 카드에 적힌, 같은 요청으로 기다리는 다른 스레드들([`crate::core::mcp::one_card`] 가 적는다).
fn also_threads(meta: &Value) -> Vec<String> {
    meta.pointer("/permissionRequest/alsoThreads")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| t.as_str().map(str::to_owned))
        .collect()
}

/// 일이 이어지고 있는 스레드 — 도는 턴·걸어 둔 예약·끝나지 않은 위임·아직 시작하지 않은 부름 가운데 하나가 있다(허락을 청한
/// 에이전트의 것이 아니어도 센다). 열린 카드가 있는 스레드의
/// `thread_status` 는 늘 `my-turn` 이라 이것을 가르지 못한다. $1 스레드들 $2 허브 TTL 초.
const GOING_SQL: &str = "select t.id::text from unnest($1::uuid[]) t(id) \
     where exists (select 1 from agent_session_live s join relay_hub h on h.hub_epoch = s.hub_epoch \
                    where s.thread_root_id = t.id and h.seen_at > now() - make_interval(secs => $2)) \
        or exists (select 1 from agent_wake w join message m on m.id = w.message_id \
                    where coalesce(m.thread_root_id, m.id) = t.id and w.fired_at is null and w.canceled_at is null) \
        or exists (select 1 from message m where m.thread_root_id = t.id and m.deleted_at is null \
                      and m.meta->>'kind' = 'delegation' and jsonb_typeof(m.meta->'delegation'->'open') = 'array' \
                      and jsonb_array_length(m.meta->'delegation'->'open') > 0) \
        or exists (select 1 from message m join wake w on w.message_id = m.id \
                    where (m.id = t.id or m.thread_root_id = t.id) and w.state in ('pending', 'delivered'))";

/// 허락 카드가 선 스레드 가운데 [`GOING_SQL`]. 못 읽으면 `None` — 화면은 멈췄는지 모르는 허락을 접지 않는다.
async fn going_threads(
    conn: &mut sqlx::PgConnection,
    rows: &[OpenRow],
) -> Option<std::collections::HashSet<String>> {
    let mut roots: Vec<String> = vec![];
    for r in rows.iter().filter(|r| r.0 == "perm") {
        roots.push(r.2.clone());
        if let Some(m) = r.8.as_deref().and_then(|m| serde_json::from_str(m).ok()) {
            roots.extend(also_threads(&m));
        }
    }
    if roots.is_empty() {
        return Some(Default::default());
    }
    match sqlx::query_scalar::<_, String>(GOING_SQL)
        .bind(&roots)
        .bind(crate::core::relay_live::RELAY_HUB_TTL_SEC as f64)
        .fetch_all(conn)
        .await
    {
        Ok(v) => Some(v.into_iter().collect()),
        Err(e) => {
            eprintln!(
                "inbox today: cannot tell which threads still run ({})",
                crate::db_trace::kind(&e)
            );
            None
        }
    }
}

/// 200개에서 자를 때 먼저 남길 차례 — 내가 정할 것(질문·일이 멈췄거나 모르는 허락), 못 한 일, 일이 도는 허락.
fn keep_rank(item: &Value) -> u8 {
    match (item["kind"].as_str(), &item["stopped"]) {
        (Some("permission"), Value::Bool(false)) => 2,
        (Some("blocked"), _) => 1,
        _ => 0,
    }
}

fn build_open(
    rows: &[OpenRow],
    seen: Option<&(String, i64)>,
    cards: &SeenCards,
    going: Option<&std::collections::HashSet<String>>,
) -> Value {
    let mut status_by_root = std::collections::HashMap::new();
    let (mut running, mut waiting) = (0, 0);
    for r in rows.iter().filter(|r| r.0 == "st") {
        let st = r.10.clone().unwrap_or_default();
        match st.as_str() {
            "running" | "received" => running += 1,
            "waiting" | "my-turn" => waiting += 1,
            _ => {}
        }
        status_by_root.insert(r.2.clone(), st);
    }
    let done = |root: &str| status_by_root.get(root).is_some_and(|s| s == "done");
    let asks: Vec<&OpenRow> = rows.iter().filter(|r| r.0 == "ask").collect();
    let fail_roots: std::collections::HashSet<&str> = rows
        .iter()
        .filter(|r| r.0 == "fail" || r.0 == "lapsed")
        .map(|r| r.2.as_str())
        .collect();
    // (정렬 열쇠, 줄)
    let mut items: Vec<(String, String, Value)> = vec![];
    for r in rows {
        let (k, id, root, channel, author, iso, ms, age) =
            (&r.0, &r.1, &r.2, &r.3, &r.4, &r.5, r.6, r.7);
        if k == "st" && (r.10.as_deref() != Some("stuck") || fail_roots.contains(root.as_str())) {
            continue;
        }
        // 막힌 스레드 줄은 머리 글 id 로 본다 — 본 뒤에 다시 막히면(시각이 더 새로우면) 다시 새것이다.
        let card = if k == "st" { Some(root) } else { id.as_ref() };
        let is_new = seen.is_none_or(|(_, s)| ms > *s)
            && card.and_then(|c| cards.get(c)).is_none_or(|s| ms > *s);
        let mut o = serde_json::Map::new();
        let push_base = |o: &mut serde_json::Map<String, Value>| {
            o.insert("threadRootId".into(), json!(root));
            o.insert("channelId".into(), json!(channel));
            o.insert("authorId".into(), json!(author));
            o.insert("question".into(), json!(r.9.clone().unwrap_or_default()));
            o.insert("createdAt".into(), json!(iso));
            o.insert("isNew".into(), json!(is_new));
            o.insert("ageDays".into(), json!(age));
        };
        let message_id: Option<String>;
        let meta: Value =
            r.8.as_deref()
                .and_then(|m| serde_json::from_str(m).ok())
                .unwrap_or(Value::Null);
        if k == "ask" {
            message_id = id.clone();
            o.insert("kind".into(), json!("ask"));
            o.insert("messageId".into(), json!(id));
            push_base(&mut o);
            // 옛 머지 거절 카드는 권한 결정이다 — 목록은 선택지를 싣지 않고 표지만 싣는다. 선택지가 없으면
            // 이미 깔린 화면도 바로 답하기 단추를 그리지 않고 스레드로 보낸다(거기에 저장소·PR·head 칸이 있다).
            let merge_denial = meta.get("mergeDenial").is_some();
            let opts = if merge_denial {
                json!([])
            } else {
                ask_options(&meta)
            };
            o.insert("options".into(), opts);
            if merge_denial {
                o.insert("mergeDenial".into(), json!(true));
            }
            let newer = asks
                .iter()
                .any(|x| x.1 != *id && x.2 == *root && x.4 == *author && x.6 > ms);
            let hint = if done(root) {
                json!("thread_done")
            } else if newer {
                json!("newer_card")
            } else {
                Value::Null
            };
            o.insert("staleHint".into(), hint);
        } else if k == "perm" {
            message_id = id.clone();
            o.insert("kind".into(), json!("permission"));
            o.insert("messageId".into(), json!(id));
            o.insert("permissionRequestId".into(), json!(r.12));
            push_base(&mut o);
            o.insert("reason".into(), json!(r.11));
            // 같은 요청으로 이 카드를 기다리는 다른 스레드(같은 채널). 제목은 [`attach_threads`] 가 단다.
            let also = also_threads(&meta);
            // 이 허락 말고는 도는 일이 없는 스레드가 하나라도 있나. 잴 수 없었으면 칸이 없다(모름).
            if let Some(g) = going {
                let stopped = !g.contains(root) || also.iter().any(|t| !g.contains(t));
                o.insert("stopped".into(), json!(stopped));
            }
            if !also.is_empty() {
                let list: Vec<Value> = also.iter().map(|t| json!({ "threadRootId": t })).collect();
                o.insert("alsoThreads".into(), json!(list));
            }
            if let Some((card, options)) = permission_card(&meta) {
                o.insert("permissionRequest".into(), card);
                o.insert("permissionOptions".into(), options);
            }
            o.insert(
                "staleHint".into(),
                if done(root) {
                    json!("thread_done")
                } else {
                    Value::Null
                },
            );
        } else {
            let mid = if k == "fail" || k == "lapsed" {
                id.clone()
            } else {
                Some(root.clone())
            };
            message_id = mid.clone();
            o.insert("kind".into(), json!("blocked"));
            o.insert("messageId".into(), json!(mid));
            push_base(&mut o);
            if k == "lapsed" {
                o.insert(
                    "lapsedPermission".into(),
                    json!({ "kind": r.10, "reason": r.11 }),
                );
            }
            if k == "fail" {
                // `code` 가 없는 실패(에이전트가 글로만 적은 것)는 null 이다.
                let f = &meta["failure"];
                o.insert(
                    "failure".into(),
                    json!({ "code": f["code"].as_str(), "retryable": f["retryable"].as_bool() }),
                );
                if let Some(at) = &r.11 {
                    o.insert("callDeniedAt".into(), json!(at));
                }
            }
            o.insert(
                "staleHint".into(),
                if done(root) {
                    json!("thread_done")
                } else {
                    Value::Null
                },
            );
        }
        let tie = message_id.unwrap_or_else(|| root.clone());
        items.push((iso.clone(), tie, Value::Object(o)));
    }
    sort_newest_first(&mut items);
    let truncated = items.len() > TODAY_OPEN_MAX;
    if truncated {
        items.sort_by_key(|x| keep_rank(&x.2));
        items.truncate(TODAY_OPEN_MAX);
        sort_newest_first(&mut items);
    }
    let items: Vec<Value> = items
        .into_iter()
        .take(TODAY_OPEN_MAX)
        .map(|x| x.2)
        .collect();
    json!({
        "items": items,
        "truncated": truncated,
        "counts": { "running": running, "waiting": waiting },
        "seenAt": seen.map(|s| s.0.clone()),
    })
}

/// My turn 순서: **최신순**(createdAt 내림차순, 같으면 messageId ?? threadRootId 내림차순).
/// 200개(`TODAY_OPEN_MAX`)에서 자를 때는 [`keep_rank`] 차례로 남기고, 같은 차례 안에서는 남는 것이 **가장 새 카드**여야 한다 — 오름차순으로 자르면
/// 카드가 쌓인 사람에게 새 카드가 안 보인다(소유자 2026-12-02 「최신순 기본」). 두 칸 모두 자리 고정
/// 꼴(ISO·uuid)이라 바이트 순서가 시각·글자 순서와 같다.
fn sort_newest_first<T>(items: &mut [(String, String, T)]) {
    items.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
}

// ── 끝난 것 ───────────────────────────────────────────────────────────

/// TS `decodeCursor` — base64url(JSON `[at, key]`), `at` 은 시각으로 읽혀야 하고 `key` 는 64자(UTF-16) 이하.
pub fn decode_cursor(s: &str) -> Option<(String, String)> {
    let bytes = b64url_decode(s)?;
    let text = String::from_utf8_lossy(&bytes);
    let v: Value = serde_json::from_str(&text).ok()?;
    let a = v.as_array()?;
    if a.len() != 2 {
        return None;
    }
    let (at, key) = (a[0].as_str()?, a[1].as_str()?);
    if !looks_like_date(at) || key.encode_utf16().count() > 64 {
        return None;
    }
    Some((at.to_string(), key.to_string()))
}

/// JS `Date.parse` 가 받는 꼴 중 ISO 꼴만(`YYYY-MM-DD`, 뒤에 `THH:MM[:SS[.f…]]` 와 `Z`·`±HH:MM`). 서버가 내는 커서는 언제나 이 꼴이다.
pub fn looks_like_date(s: &str) -> bool {
    let b = s.as_bytes();
    let d = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    let date_ok = b.len() >= 10
        && (0..4).all(d)
        && b[4] == b'-'
        && d(5)
        && d(6)
        && b[7] == b'-'
        && d(8)
        && d(9);
    if !date_ok {
        return false;
    }
    let mut i = 10;
    if i == b.len() {
        return true;
    }
    if b[i] != b'T' {
        return false;
    }
    i += 1;
    if !(d(i) && d(i + 1) && b.get(i + 2) == Some(&b':') && d(i + 3) && d(i + 4)) {
        return false;
    }
    i += 5;
    if b.get(i) == Some(&b':') {
        if !(d(i + 1) && d(i + 2)) {
            return false;
        }
        i += 3;
        if b.get(i) == Some(&b'.') {
            i += 1;
            let start = i;
            while d(i) {
                i += 1;
            }
            if i == start {
                return false;
            }
        }
    }
    match &b[i..] {
        [] | [b'Z'] => true,
        [b'+' | b'-', h1, h2, b':', m1, m2] => [h1, h2, m1, m2].iter().all(|c| c.is_ascii_digit()),
        _ => false,
    }
}

/// TS `encodeCursor` — `JSON.stringify([at, key])` 의 base64url.
pub fn encode_cursor(at: &str, key: &str) -> String {
    b64url(serde_json::to_string(&[at, key]).expect("json").as_bytes())
}

/// `GET /inbox/today/done` 의 질의 — TS zod `{ since: string max 200?, limit: coerce int 1..=50? }`.
pub fn parse_done_query(raw: Option<&str>) -> Result<(Option<String>, Option<i64>), &'static str> {
    let (mut since, mut limit) = (None, None);
    for (k, v) in crate::directory::form_pairs(raw.unwrap_or("")) {
        match k.as_str() {
            "since" => {
                if since.is_some() {
                    return Err("duplicate query key");
                }
                if v.encode_utf16().count() > 200 {
                    return Err("since too long");
                }
                since = Some(v);
            }
            "limit" => {
                if limit.is_some() {
                    return Err("duplicate query key");
                }
                let n = crate::directory::coerce_int(&v).ok_or("limit must be an integer")?;
                if !(1..=TODAY_DONE_MAX).contains(&n) {
                    return Err("limit out of range");
                }
                limit = Some(n);
            }
            _ => {}
        }
    }
    Ok((since, limit))
}

fn done_version_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let vis = &frags().vis;
        format!(
            "select
       (select concat_ws('|', count(*) filter (where m.deleted_at is null and {vis}),
                         count(*) filter (where m.deleted_at is not null and {vis}),
                         max(i.id) filter (where {vis}),
                         max(m.edited_at) filter (where {vis})::text,
                         md5(coalesce(string_agg(distinct m.channel_id::text, ',') filter (where {vis}), '')))
          from inbox i join message m on m.id = i.message_id join channel c on c.id = m.channel_id
         where i.account_id = $1::uuid) as inbox,
       (select md5(coalesce(string_agg(ts.root_id::text || ':' || ts.status || ':' || ts.updated_at::text || ':' || (rm.deleted_at is null)::text,
                                       ',' order by ts.root_id), ''))
          from thread_status ts join message rm on rm.id = ts.root_id
         where ts.root_id in (
           select coalesce(m.thread_root_id, m.id)
             from inbox i join message m on m.id = i.message_id join channel c on c.id = m.channel_id
            where i.account_id = $1::uuid and m.deleted_at is null and {vis})) as st,
       (select seen_at::text from inbox_view_cursor where account_id = $1::uuid) as seen,
       ((now() at time zone 'utc')::date)::text as day"
        )
    })
}

const DEFAULT_SINCE: &str = "select to_char(coalesce((select nullif(seen_at, 'epoch'::timestamptz) from inbox_view_cursor where account_id = $1::uuid),
                       (date_trunc('day', now() at time zone 'utc') - interval '1 day') at time zone 'utc') at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')";

fn done_rows_sql() -> &'static str {
    static S: OnceLock<String> = OnceLock::new();
    S.get_or_init(|| {
        let (vis, body) = (&frags().vis, &frags().body);
        format!(
            "with vis as (
       select m.id, coalesce(m.thread_root_id, m.id) as root, m.channel_id, m.author_id, m.created_at, m.meta, i.reason
         from inbox i join message m on m.id = i.message_id join channel c on c.id = m.channel_id
        where i.account_id = $1::uuid and m.deleted_at is null and {vis}
     ), items as (
       select distinct on (v.id) 'report'::text as kind, 'r' || v.id::text as key, v.id, v.root, v.channel_id, v.author_id,
              v.created_at as at_ts
         from vis v
        where (v.meta->>'kind' = 'report' or v.reason = 'delegation_done') and v.created_at >= $2::timestamptz
       union all
       select 'thread_done', 't' || ts.root_id::text, ts.root_id, ts.root_id, rm.channel_id, rm.author_id, ts.updated_at
         from thread_status ts join message rm on rm.id = ts.root_id
        where ts.status = 'done' and ts.updated_at >= $2::timestamptz and rm.deleted_at is null
          and exists (select 1 from vis where vis.root = ts.root_id)
     )
     select it.kind, it.key, it.id::text, it.root::text, it.channel_id::text, it.author_id::text,
            left({body}, {TEXT_MAX}) as body,
            to_char(it.at_ts at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') as at
       from items it join message m on m.id = it.id
      where (it.at_ts, it.key) > ($2::timestamptz, $3::text)
      order by it.at_ts, it.key
      limit $4"
        )
    })
}

type DoneRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
);

/// `GET /inbox/today/done`.
pub async fn done(
    State(pool): State<PgPool>,
    RequireAccount(me, _): RequireAccount,
    headers: HeaderMap,
    RawQuery(raw): RawQuery,
) -> Response {
    let (since_raw, limit) = match parse_done_query(raw.as_deref()) {
        Ok(q) => q,
        Err(m) => return json_err(StatusCode::BAD_REQUEST, "invalid_request", m),
    };
    let since = match since_raw.as_deref() {
        None => None,
        Some(s) => match decode_cursor(s) {
            Some(c) => Some(c),
            None => {
                return json_err(
                    StatusCode::BAD_REQUEST,
                    "bad_cursor",
                    "since is not a cursor from this endpoint",
                );
            }
        },
    };
    let limit = limit.unwrap_or(TODAY_DONE_MAX);
    let v = sqlx::query_as::<_, (Option<String>, Option<String>, Option<String>, String)>(
        done_version_sql(),
    )
    .bind(&me.id)
    .fetch_one(&pool)
    .await;
    let (inbox, st, seen, day) = match v {
        Ok(v) => v,
        Err(e) => return internal(e),
    };
    // JS 템플릿 글자는 null 을 "null" 로 쓴다(`${row.inbox}`) — seen 만 `?? ''`.
    let version = format!(
        "done|{}|{}|{}|{day}|{}|{limit}",
        inbox.as_deref().unwrap_or("null"),
        st.as_deref().unwrap_or("null"),
        seen.unwrap_or_default(),
        since_raw.as_deref().unwrap_or("")
    );
    let etag = etag_for(&me.id, &version);
    if not_modified(&headers, &etag) {
        return with_tag(StatusCode::NOT_MODIFIED.into_response(), &etag);
    }
    match done_body(&pool, &me.id, since, limit).await {
        Ok(b) => with_tag(ok_json(&b), &etag),
        Err(e) => internal(e),
    }
}

async fn done_body(
    pool: &PgPool,
    account: &str,
    since: Option<(String, String)>,
    limit: i64,
) -> Result<Value, sqlx::Error> {
    let since = match since {
        Some(s) => s,
        None => {
            let at: String = sqlx::query_scalar(DEFAULT_SINCE)
                .bind(account)
                .fetch_one(pool)
                .await?;
            (at, String::new())
        }
    };
    let mut conn = crate::core::read_gate::conn(pool).await?;
    let rows: Vec<DoneRow> = sqlx::query_as(done_rows_sql())
        .bind(account)
        .bind(&since.0)
        .bind(&since.1)
        .bind(limit + 1)
        .fetch_all(&mut *conn)
        .await?;
    drop(conn);
    let more = rows.len() as i64 > limit;
    let rows = &rows[..rows.len().min(limit as usize)];
    let items: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({ "kind": r.0, "messageId": r.2, "threadRootId": r.3, "channelId": r.4,
                    "authorId": r.5, "body": r.6, "at": r.7 })
        })
        .collect();
    let (last_at, last_key) = rows
        .last()
        .map(|r| (r.7.clone(), r.1.clone()))
        .unwrap_or(since);
    let cursor = encode_cursor(&last_at, &last_key);
    Ok(json!({
        "items": items,
        "nextCursor": if more { Value::String(cursor.clone()) } else { Value::Null },
        "cursor": cursor,
        "cursorAt": last_at,
    }))
}

/// `PUT /inbox/today/seen` — TS 와 같은 순서로 거절한다: 본문(fastify, 익명도 400/415) → 401 → zod(400) → JS `Date`(500).
/// seen 은 `greatest()` 로만 오르고 미래는 지금으로 자른다. 실제로 올랐으면 **같은 트랜잭션에서** `inbox.updated` 를 낸다
/// (TS 는 쓰기 뒤 메모리로 낸다 — 여기선 outbox 라 롤백되면 이벤트도 없다).
pub async fn put_seen(
    State(st): State<crate::routes::AppState>,
    req: axum::extract::Request,
) -> Response {
    use crate::write::{Body, read_body, zod_datetime_offset};
    let (mut parts, body) = req.into_parts();
    let body = match read_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let me = match <RequireAccount as axum::extract::FromRequestParts<()>>::from_request_parts(
        &mut parts,
        &(),
    )
    .await
    {
        Ok(RequireAccount(me, _)) => me,
        Err(r) => return r,
    };
    if let Body::Json(Value::Object(o)) = &body
        && let Some(cards) = o.get("cards")
    {
        return put_seen_cards(&st, &me.id, cards, o.contains_key("upTo")).await;
    }
    let up_to = match &body {
        Body::Json(Value::Object(o)) => o.get("upTo"),
        _ => None,
    };
    let iso = match up_to.and_then(Value::as_str).map(zod_datetime_offset) {
        Some(Ok(Some(iso))) => iso,
        Some(Ok(None)) => {
            return json_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "internal error",
            );
        }
        _ => {
            return json_err(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "upTo must be an ISO datetime with offset",
            );
        }
    };
    let Some(write) = st.write.as_ref() else {
        // 마운트 조건(쓰기 풀)이 있으니 여기 오지 않는다.
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        );
    };
    match mark_seen(write, &me.id, &iso).await {
        Ok(seen) => crate::directory::json_ok(json!({ "seenAt": seen }).to_string()),
        Err(e) => internal(e),
    }
}

/// 한 번에 받는 카드 수 — 목록이 싣는 최대([`TODAY_OPEN_MAX`])와 같다.
const SEEN_CARDS_MAX: usize = TODAY_OPEN_MAX;

/// `PUT /inbox/today/seen { cards: [글 id…] }` — 그 카드들만 「봤음」으로 둔다(목록 전체를 본 시각 `upTo` 와 같이 보내지 않는다).
async fn put_seen_cards(
    st: &crate::routes::AppState,
    account: &str,
    cards: &Value,
    with_up_to: bool,
) -> Response {
    let ids: Option<Vec<String>> = cards.as_array().and_then(|a| {
        a.iter()
            .map(|v| v.as_str().filter(|s| crate::lists::is_zod_uuid(s)))
            .map(|v| v.map(str::to_owned))
            .collect()
    });
    let ids = match ids {
        Some(ids) if !with_up_to && (1..=SEEN_CARDS_MAX).contains(&ids.len()) => ids,
        _ => {
            return json_err(
                StatusCode::BAD_REQUEST,
                "invalid_request",
                "cards must be 1 to 200 message ids, without upTo",
            );
        }
    };
    let Some(write) = st.write.as_ref() else {
        return json_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        );
    };
    match mark_cards_seen(write, account, &ids).await {
        Ok(()) => crate::directory::json_ok(json!({ "ok": true }).to_string()),
        Err(e) => internal(e),
    }
}

/// 볼 수 있는 글만 적는다. 볼 수 없거나 없는 id 는 조용히 빠진다 — 있는지 없는지를 알려 주지 않는다. 시험이 부르려고 `pub`.
pub async fn mark_cards_seen(
    pool: &PgPool,
    account: &str,
    ids: &[String],
) -> Result<(), sqlx::Error> {
    static S: OnceLock<String> = OnceLock::new();
    let sql = S.get_or_init(|| {
        let vis = &frags().vis;
        format!(
            "with add as (
       select jsonb_object_agg(m.id::text, floor(extract(epoch from now()) * 1000)::bigint) as cards
         from message m join channel c on c.id = m.channel_id
        where m.id = any($2::uuid[]) and {vis}
     )
     insert into inbox_view_cursor as v (account_id, seen_at, seen_cards)
       select $1::uuid, 'epoch'::timestamptz, add.cards from add where add.cards is not null
     on conflict (account_id) do update set updated_at = now(), seen_cards = (
       select jsonb_object_agg(x.key, x.value) from (
         select e.key, e.value from jsonb_each(v.seen_cards || excluded.seen_cards) e
          where e.value::bigint > extract(epoch from now() - interval '30 days') * 1000
          order by e.value::bigint desc limit 1000) x)"
        )
    });
    let mut tx = pool.begin().await?;
    let done = sqlx::query(sql.as_str())
        .bind(account)
        .bind(ids)
        .execute(&mut *tx)
        .await?;
    if done.rows_affected() > 0 {
        crate::write::emit_event(
            &mut tx,
            &json!({ "type": "inbox.updated", "accountId": account }),
        )
        .await?;
    }
    tx.commit().await
}

/// TS `markSeen` + `emitEvent` — 돌려주는 값은 밀리초 ISO(UTC) 의 seenAt.
async fn mark_seen(
    pool: &PgPool,
    account_id: &str,
    up_to_iso: &str,
) -> Result<String, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let (seen, changed): (String, bool) = sqlx::query_as(
        "with prev as (select seen_at from inbox_view_cursor where account_id = $1::uuid), \
         up as ( \
           insert into inbox_view_cursor as v (account_id, seen_at) values ($1::uuid, least($2::timestamptz, now())) \
           on conflict (account_id) do update \
             set seen_at = greatest(v.seen_at, excluded.seen_at), \
                 updated_at = case when excluded.seen_at > v.seen_at then now() else v.updated_at end \
           returning v.seen_at) \
         select to_char(date_trunc('milliseconds', up.seen_at) at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"'), \
                (select seen_at from prev) is null \
                  or date_trunc('milliseconds', up.seen_at) <> date_trunc('milliseconds', (select seen_at from prev)) \
           from up",
    )
    .bind(account_id)
    .bind(up_to_iso)
    .fetch_one(&mut *tx)
    .await?;
    if changed {
        crate::write::emit_event(
            &mut tx,
            &json!({ "type": "inbox.updated", "accountId": account_id }),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(seen)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_items_are_newest_first_so_cap_keeps_newest() {
        let mut v = vec![
            (
                "2026-12-01T00:00:00.000000Z".to_string(),
                "a".to_string(),
                1,
            ),
            (
                "2026-12-02T00:00:00.000000Z".to_string(),
                "a".to_string(),
                2,
            ),
            (
                "2026-12-02T00:00:00.000000Z".to_string(),
                "b".to_string(),
                3,
            ),
        ];
        sort_newest_first(&mut v);
        assert_eq!(v.iter().map(|x| x.2).collect::<Vec<_>>(), vec![3, 2, 1]);
    }

    #[test]
    fn if_none_match_is_a_weak_list_comparison() {
        let hit = |v: &'static str| {
            let mut h = HeaderMap::new();
            h.insert(header::IF_NONE_MATCH, HeaderValue::from_static(v));
            not_modified(&h, "\"a\"")
        };
        assert!(hit("\"a\""));
        assert!(hit("\"b\", W/\"a\""));
        assert!(!hit("\"b\""));
        assert!(!not_modified(&HeaderMap::new(), "\"a\""));
    }

    #[test]
    fn counts_are_left_out_only_when_asked() {
        assert!(wants_counts(None));
        assert!(wants_counts(Some("counts=1&x=0")));
        assert!(!wants_counts(Some("counts=0")));
    }

    fn ask_row(id: &str, meta: Value) -> OpenRow {
        (
            "ask".into(),
            Some(id.into()),
            "root".into(),
            Some("ch".into()),
            Some("author".into()),
            "2026-12-02T00:00:00.000000Z".into(),
            1,
            0,
            Some(meta.to_string()),
            Some("q".into()),
            None,
            None,
            None,
        )
    }

    /// 옛 머지 거절 카드는 표지만 싣고 선택지는 싣지 않는다 — 목록에서 바로 답할 수 없어야 한다. 보통 물음은 그대로다.
    #[test]
    fn merge_denial_card_carries_mark_and_no_options() {
        let ask = json!({ "options": [{ "id": "retry", "label": "retry" }, { "id": "later", "label": "later" }] });
        let rows = vec![
            ask_row("a", json!({ "kind": "ask", "ask": ask })),
            ask_row(
                "b",
                json!({ "kind": "ask", "ask": ask, "mergeDenial": { "repo": "o/r", "number": 1 } }),
            ),
        ];
        let out = build_open(&rows, None, &SeenCards::new(), None);
        let item = |id: &str| {
            out["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|i| i["messageId"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(item("a")["options"].as_array().unwrap().len(), 2);
        assert!(item("a").get("mergeDenial").is_none());
        assert_eq!(item("b")["kind"], "ask");
        assert_eq!(item("b")["options"], json!([]));
        assert_eq!(item("b")["mergeDenial"], json!(true));
    }

    #[test]
    fn b64url_round_trip_and_node_alphabets() {
        for s in ["", "f", "fo", "foo", "foob", "fooba", "foobar"] {
            assert_eq!(b64url_decode(&b64url(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(b64url(b"\xfb\xff"), "-_8");
        assert_eq!(b64url_decode("+/8=").unwrap(), b"\xfb\xff");
        assert!(b64url_decode("a b").is_none());
    }

    #[test]
    fn etag_shape() {
        let e = etag_for("00000000-0000-0000-0000-000000000001", "open|x||2026-11-13");
        assert_eq!(e.len(), 34);
        assert!(e.starts_with('"') && e.ends_with('"'));
        assert_ne!(
            e,
            etag_for("00000000-0000-0000-0000-000000000002", "open|x||2026-11-13"),
            "계정이 섞인다"
        );
    }

    #[test]
    fn cursor_round_trip_and_rejects() {
        let c = encode_cursor(
            "2026-11-13T06:00:00.123456Z",
            "r00000000-0000-0000-0000-000000000001",
        );
        assert_eq!(
            decode_cursor(&c),
            Some((
                "2026-11-13T06:00:00.123456Z".into(),
                "r00000000-0000-0000-0000-000000000001".into()
            ))
        );
        assert!(decode_cursor("not json").is_none());
        assert!(decode_cursor(&b64url(br#"["2026-11-13"]"#)).is_none());
        assert!(decode_cursor(&b64url(br#"["nope","k"]"#)).is_none());
        assert!(
            decode_cursor(&b64url(
                format!("[\"2026-11-13\",\"{}\"]", "k".repeat(65)).as_bytes()
            ))
            .is_none()
        );
        assert!(decode_cursor(&b64url(br#"[1,"k"]"#)).is_none());
    }

    #[test]
    fn date_shapes() {
        for ok in [
            "2026-11-13",
            "2026-11-13T06:00",
            "2026-11-13T06:00:01",
            "2026-11-13T06:00:01.5Z",
            "2026-11-13T06:00:01+09:00",
        ] {
            assert!(looks_like_date(ok), "{ok}");
        }
        for bad in [
            "",
            "2026-1-13",
            "2026-11-13T6:00",
            "2026-11-13T06:00:01.Z",
            "2026-11-13 06:00",
            "x",
        ] {
            assert!(!looks_like_date(bad), "{bad}");
        }
    }

    #[test]
    fn done_query_follows_zod() {
        assert_eq!(parse_done_query(None), Ok((None, None)));
        assert_eq!(parse_done_query(Some("limit=5&x=1")), Ok((None, Some(5))));
        assert!(parse_done_query(Some("limit=0")).is_err());
        assert!(parse_done_query(Some("limit=51")).is_err());
        assert!(parse_done_query(Some(&format!("since={}", "a".repeat(201)))).is_err());
        assert!(parse_done_query(Some("since=a&since=b")).is_err());
    }

    #[test]
    fn golden_fragments_load() {
        assert!(frags().vis.contains("cm_vis.account_id = $1::uuid"));
        assert!(frags().body.contains("m.body"));
    }
}
