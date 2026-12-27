//! EC5 — MCP `thread.decision`: 스레드 공용 결정 장부(쓰기·뒤집기·읽기). 표는 마이그 245 `thread_decision`.
//!
//! - 한 줄 = **사람 글 id + 원문 구간 + 이름표(40자)**. 장부는 요지를 쓰지 않는다 — 읽을 때 서버가 원문에서 구간을 잘라 싣는다.
//! - 근거 글 검증(쓰기 때, 한 트랜잭션): 지워지지 않은 `user` 글 · 자동화가 쓰지 않음 · 작성자가 살아 있는 사람 계정이거나
//!   (EC10b) **사람이 답한 카드**(답한 이가 살아 있는 사람, 권한·머지 카드 아님 — 원문은 고른 답 이름표 + 덧붙인 답, 말한 이는 답한 사람)이고,
//!   (가) 이 스레드의 글이거나 (나) **위임 사슬 위쪽** — 이 스레드에 있는 에이전트 글의 `meta.laneOrigin.messageId` 가 그 글이다.
//!   `laneOrigin` 은 글 쓰기 한 길([`crate::core::chat_lane`])이 확인된 원인에서만 찍고, 도구 인자로 실을 수 없다.
//!   그리고 근거 글 작성자가 지금도 그 채널을 보고, **쓰는 에이전트도 그 채널을 본다**(위쪽 글이 다른 채널이면 그 채널도).
//! - 읽기는 각 줄의 근거 채널을 **읽는 계정**이 볼 때만 원문 구간을 싣고, 아니면 `hidden: true` 로 글자를 빼고 싣는다.
//! - 중복(s119 P1): 같은 근거 글·같은 종류에 구간이 겹치는 살아 있는 줄이 있으면 새로 넣지 않고 그 줄 id 를 `duplicate: true` 로 돌려준다.
//! - 뒤집기: `supersedes` 의 옛 줄(같은 스레드, 아직 안 뒤집힘)에 새 줄 id 를 찍는다. 뒤집힌 줄은 읽기에서 빠진다(`includeSuperseded` 로 볼 수 있다).
//! - 단계 범위: `stepId` 가 있는 줄은 그 단계가 계획판에서 끝(done)이거나 지워졌으면 읽기에서 빠진다(행은 남는다).
//! - 수명(C3, 마이그 255 `lifespan`, 도구 칸 `until`): `answered` 줄은 근거 글 뒤에 **그 줄을 올린 에이전트의 완료 보고**(`meta.kind = 'report'`)가
//!   이 스레드에 서면 읽기에서 빠진다(행은 남는다). 문구는 보지 않는다 — 줄을 올리는 쪽이 수명을 적고 서버는 보고 글이 섰는지만 본다.
//! - 쓰기 풀은 [`THREAD_DECISION_PRIVILEGES`] 가 다 있을 때만 붙는다(`main.rs`). 읽기는 읽기 풀로 한다.
use super::respond::text_result;
use super::tools::err;
use crate::auth::Account;
use crate::core::turn_principal::{self, Side};
use serde_json::{Map, Value, json};
use sqlx::PgPool;

/// 쓰기 역할에 있어야 하는 권한 — homelab GRANT 와 같아야 한다.
pub const THREAD_DECISION_PRIVILEGES: &[(&str, &str)] = &[
    ("thread_decision", "SELECT"),
    ("thread_decision", "INSERT"),
    ("thread_decision", "UPDATE"),
];

/// 이름표 상한(글자).
pub const LABEL_MAX: usize = 40;
/// 구간 상한(글자) — 마이그 245 의 check 와 같다.
pub const SPAN_MAX: usize = 2000;
/// 한 스레드의 살아 있는(안 뒤집힌) 줄 상한.
pub const ACTIVE_MAX: i64 = 200;
/// 한 번에 뒤집을 수 있는 옛 줄 수.
pub const SUPERSEDES_MAX: usize = 16;

const KINDS: &[&str] = &["directive", "decision", "scope", "close"];
/// C3 — 줄의 수명. 마이그 255 의 check 와 같다.
const UNTILS: &[&str] = &["standing", "answered"];

/// EC10b — 카드 답 꼴인가(SQL 조건, 별칭 `m`): 답(`meta.ask.answeredWith`)이 적혔고 글쓴이가 사람이 아니다(카드는 에이전트가 세운다 —
/// 사람 글이 `meta.ask` 를 실어도 이 갈래로 읽지 않는다).
macro_rules! is_card {
    () => {
        "(jsonb_typeof(m.meta->'ask') = 'object' and coalesce(m.meta->'ask'->>'answeredWith', '') <> '' \
          and not exists(select 1 from account c where c.id = m.author_id and c.kind = 'human'))"
    };
}

/// EC10b — 근거로 받는 카드 답: [`is_card!`] 이고, 답한 이(`answeredBy`)가 살아 있는 사람 계정이며,
/// - 권한·머지류 카드가 아니다 — 결정이 TS 길로 가는 표지(`ask.rs` `TS_ONLY_MARKERS`) 넷 모두. 시험이 상수와 이 목록을 묶는다.
/// - 거울 카드(`meta.ask.mirrorOf`)가 아니다 — 거울의 선택지 이름표는 거울을 세운 에이전트가 쓴 값이고 범위도 원본이 아니라
///   거울 자리로 읽히므로, 근거로는 원본 카드를 쓴다(원본에는 범위 규칙이 그대로 걸린다).
///
/// `answeredBy` 는 글자로 견준다(모양이 틀려도 캐스트 오류가 나지 않게).
macro_rules! card_answered {
    () => {
        concat!(
            "(",
            is_card!(),
            " and not jsonb_exists_any(m.meta, array['permissionRequest', 'permissionMirror', 'mergeDenial', 'chainBackstop']) \
              and m.meta->'ask'->>'mirrorOf' is null \
              and exists(select 1 from account b where b.kind = 'human' and b.deleted_at is null and b.disabled_at is null \
                         and b.id::text = m.meta->'ask'->>'answeredBy'))"
        )
    };
}

/// EC10b — 근거 글의 말한 이: 카드 답이면 답한 사람, 아니면 글 작성자.
macro_rules! source_author {
    () => {
        concat!(
            "(case when ",
            is_card!(),
            " then m.meta->'ask'->>'answeredBy' else m.author_id::text end)"
        )
    };
}

/// EC10b — 근거 글의 원문: 카드 답이면 **사람이 고른 답 이름표(+ 직접 덧붙인 답)** 만 — 에이전트가 쓴 물음은 사람 말이 아니라 넣지 않는다.
/// 이름표는 고른 선택지(`options[].id == answeredWith`)의 `label`, 없으면 `answeredWith` 그대로. 묶음 「추천대로 일괄」 답(`answeredVia`)은
/// 줄마다 고른 것이 아니라 끝에 「(일괄 답)」 표지를 붙인다. 쓰기·읽기가 같은 식을 써서 구간이 맞는다.
macro_rules! source_body {
    () => {
        concat!(
            "(case when ",
            is_card!(),
            " then coalesce((select o->>'label' from jsonb_array_elements(case when jsonb_typeof(m.meta->'ask'->'options') = 'array' \
                                  then m.meta->'ask'->'options' else '[]'::jsonb end) o \
                             where o->>'id' = m.meta->'ask'->>'answeredWith' and coalesce(o->>'label', '') <> '' limit 1), \
                            m.meta->'ask'->>'answeredWith') \
                   || coalesce(' — ' || nullif(m.meta->'ask'->>'answeredText', ''), '') \
                   || case when coalesce(m.meta->'ask'->>'answeredVia', '') <> '' then ' (일괄 답)' else '' end \
              else m.body end)"
        )
    };
}

/// 근거 글 — (가) 사람이 쓴 `user` 글, 또는 (나, EC10b) 사람이 답한 카드. 둘 다 지워지지 않았고 자동화가 쓰지 않았다.
/// (채널, 말한 이, 원문, edited_at, 이 스레드 글인가). 카드 답의 말한 이·원문은 [`source_author!`]·[`source_body!`].
const SOURCE_SQL: &str = concat!(
    "select m.channel_id::text, ",
    source_author!(),
    ", ",
    source_body!(),
    ", m.edited_at::text, coalesce(m.thread_root_id, m.id) = $2::uuid \
     from message m join account a on a.id = m.author_id \
     where m.id = $1::uuid and m.deleted_at is null and m.kind = 'user' \
       and not jsonb_exists(m.meta, 'automation') \
       and ((a.kind = 'human' and a.deleted_at is null and a.disabled_at is null) or ",
    card_answered!(),
    ")"
);

/// 위임 사슬 위쪽인가 — 이 스레드의 지워지지 않은 에이전트 글이 그 글을 원점(`laneOrigin`)으로 실어 왔다.
const UPPER_SQL: &str = "select 1::int4 from message d join account a on a.id = d.author_id \
     where coalesce(d.thread_root_id, d.id) = $2::uuid and d.deleted_at is null and a.kind = 'agent' \
       and d.meta->'laneOrigin'->>'messageId' = $1::text limit 1";

/// security n2 — 살아 있는 줄 상한을 세기 전에 그 스레드 쓰기를 한 줄로 세운다(거래가 끝나면 풀린다). 권한이 필요 없다.
const THREAD_LOCK_SQL: &str =
    "select pg_advisory_xact_lock(hashtextextended('thread_decision:' || $1, 0))";

const ACTIVE_COUNT_SQL: &str = "select count(*)::int8 from thread_decision \
     where thread_root_id = $1::uuid and superseded_by is null";

/// 뒤집을 옛 줄 잠그기 — 같은 스레드의 것만.
/// security C2 — 옛 줄마다 근거 글이 새 근거 글보다 늦지 않은가(`$3` = 새 근거 글 id). 같은 글을 다시 자르는 것은 받는다.
const LOCK_OLD_SQL: &str = "select d.id::text, d.superseded_by is not null, \
       (d.source_message_id <> $3::uuid and m.created_at >= (select created_at from message where id = $3::uuid)) \
     from thread_decision d join message m on m.id = d.source_message_id \
     where d.thread_root_id = $1::uuid and d.id = any($2::uuid[]) for update of d";

const INSERT_SQL: &str = concat!(
    "insert into thread_decision (thread_root_id, kind, source_message_id, span_start, span_end, source_edited_at, \
       label, step_id, author_id, supersedes, lifespan, asker_side, step_closed_by) \
     values ($1::uuid, $2, $3::uuid, $4, $5, $6::timestamptz, $7, $8, $9::uuid, $10::uuid[], $11, $12, $13) \
     returning id::text, ",
    crate::iso!("created_at")
);

/// s119 P1 — 같은 사람 말이 두 번 처분되는 것을 막는다: 같은 스레드·같은 근거 글·같은 종류에 구간이 겹치는(반열린 [s, e))
/// 살아 있는 줄. 이번에 뒤집을 줄(`$6`)은 빼고 본다(같은 글을 다시 자르는 뒤집기는 받는다). 스레드 advisory lock 안에서 부르므로
/// 두 턴이 동시에 써도 두 번째가 첫 줄을 본다 — 부분 unique 색인(마이그)이 필요 없다.
const DUPLICATE_SQL: &str = concat!(
    "select id::text, ",
    crate::iso!("created_at"),
    " from thread_decision \
     where thread_root_id = $1::uuid and source_message_id = $2::uuid and kind = $3 and superseded_by is null \
       and span_start < $5 and $4 < span_end and not (id = any($6::uuid[])) \
       and (asker_side is null or $7::text is not null) \
     order by created_at, id limit 1"
);

const SUPERSEDE_SQL: &str = "update thread_decision set superseded_by = $2::uuid, superseded_at = now() \
     where id = any($1::uuid[]) and superseded_by is null";

/// 읽기 — 한 스레드의 줄 전부(오래된 것부터). 근거 글 본문·채널은 같이 읽는다.
/// 뒤쪽 칸(C3): 수명, 그리고 `answered` 줄에 답이 섰는가 — 근거 글 뒤에 그 줄을 올린 에이전트의 완료 보고가 이 스레드에 있다.
/// 맨 끝 두 칸: 그 보고가 **줄의 말한 이가 시킨 일**에서 나온 것도 있는가 · 그 단계를 누구의 일에서 끝냈나(마이그 291).
const LIST_SQL: &str = concat!(
    "select d.id::text, d.kind, d.source_message_id::text, d.span_start, d.span_end, d.label, d.step_id, \
       d.author_id::text, d.supersedes::text[], d.superseded_by::text, ",
    crate::iso!("d.created_at"),
    ", m.channel_id::text, ",
    source_author!(),
    ", ",
    source_body!(),
    ", \
       (m.deleted_at is not null), (m.edited_at is distinct from d.source_edited_at), d.lifespan, \
       (d.lifespan = 'answered' and exists(select 1 from message r \
          where coalesce(r.thread_root_id, r.id) = d.thread_root_id and r.author_id = d.author_id \
            and r.deleted_at is null and r.meta->>'kind' = 'report' and r.created_at > m.created_at)), d.asker_side, \
       (d.lifespan = 'answered' and exists(select 1 from message r \
          where coalesce(r.thread_root_id, r.id) = d.thread_root_id and r.author_id = d.author_id \
            and r.deleted_at is null and r.meta->>'kind' = 'report' and r.created_at > m.created_at \
            and r.principal_account_id::text = ",
    source_author!(),
    ")), d.step_closed_by \
     from thread_decision d join message m on m.id = d.source_message_id \
     where d.thread_root_id = $1::uuid order by d.created_at, d.id"
);

/// 뒤집을 옛 줄마다 말한 이와, 시킨 사람을 모르는 턴이 올린 줄인지. [`LOCK_OLD_SQL`] 로 잠근 뒤에 읽는다.
const OLD_SPEAKERS_SQL: &str = concat!(
    "select ",
    source_author!(),
    ", d.asker_side is not null from thread_decision d join message m on m.id = d.source_message_id \
     join account a on a.id = m.author_id \
     where d.thread_root_id = $1::uuid and d.id = any($2::uuid[])"
);

/// 이 스레드의 줄이 매인 단계들.
const LINE_STEPS_SQL: &str = "select distinct step_id from thread_decision \
     where thread_root_id = $1::uuid and step_id is not null";

const STEP_CLOSED_BY_SQL: &str = "update thread_decision set step_closed_by = $3 \
     where thread_root_id = $1::uuid and step_id = any($2::text[])";

const PLAN_DOC_SQL: &str = "select doc::text from thread_plan where root_id = $1::uuid";

/// 쓰기 인자.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Add {
    pub kind: String,
    pub source: String,
    pub span: Option<(usize, usize)>,
    /// C2 — 구간을 좌표 대신 **원문에서 옮긴 글자**로 준다. 서버가 원문에서 찾아 구간으로 바꾼다([`find_quote`]).
    pub quote: Option<String>,
    pub label: String,
    pub step: Option<String>,
    pub supersedes: Vec<String>,
    /// C3 — 수명(`standing` 기본 · `answered` = 답이 서면 닫힘).
    pub until: String,
}

#[derive(Debug, PartialEq, Eq)]
enum Args {
    Read {
        root: String,
        include_superseded: bool,
    },
    Write {
        root: String,
        add: Add,
    },
}

fn is_step_id(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 2
        && b.len() <= 5
        && b[0] == b's'
        && (b'1'..=b'9').contains(&b[1])
        && b[2..].iter().all(u8::is_ascii_digit)
}

/// 인자 읽기. 꼴은 zod 관문(골든 스키마)이 이미 봤다 — 여기서는 스키마로 못 거르는 것만 `Err(code, 문구)`.
fn parse(args: &Value) -> Result<Args, (&'static str, String)> {
    let bad = |m: &str| ("bad_request", m.to_owned());
    let o = args
        .as_object()
        .ok_or_else(|| bad("arguments must be an object"))?;
    let root = o
        .get("threadRootId")
        .and_then(Value::as_str)
        .filter(|s| crate::core::channels::is_uuid(s))
        .ok_or_else(|| bad("threadRootId must be a uuid"))?
        .to_ascii_lowercase();
    let Some(add) = o.get("add") else {
        let include_superseded = o
            .get("includeSuperseded")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        return Ok(Args::Read {
            root,
            include_superseded,
        });
    };
    let a = add
        .as_object()
        .ok_or_else(|| bad("add must be an object"))?;
    Ok(Args::Write {
        root,
        add: parse_add(a, "add")?,
    })
}

/// 장부 한 줄 인자 — `thread.decision` 의 `add` 와 답 도구(post·report·ask)의 `decisions[i]`([`super::disposal`])가 같이 쓴다.
/// `at` 은 오류 글에 적을 자리 이름(`add`·`decisions[0]`).
pub(super) fn parse_add(a: &Map<String, Value>, at: &str) -> Result<Add, (&'static str, String)> {
    let bad = |m: &str| ("bad_request", format!("{at}.{m}"));
    let kind = a
        .get("kind")
        .and_then(Value::as_str)
        .filter(|k| KINDS.contains(k))
        .ok_or_else(|| bad("kind must be directive|decision|scope|close"))?
        .to_owned();
    let source = a
        .get("sourceMessageId")
        .and_then(Value::as_str)
        .filter(|s| crate::core::channels::is_uuid(s))
        .ok_or_else(|| bad("sourceMessageId must be a uuid"))?
        .to_ascii_lowercase();
    let label = a
        .get("label")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .ok_or_else(|| bad("label is required"))?;
    if label.chars().count() > LABEL_MAX {
        return Err((
            "label_too_long",
            format!("{at}.label is at most {LABEL_MAX} characters"),
        ));
    }
    let span = match a.get("span") {
        None | Some(Value::Null) => None,
        Some(s) => {
            let n = |k: &str| s.get(k).and_then(Value::as_u64).map(|v| v as usize);
            let (Some(start), Some(end)) = (n("start"), n("end")) else {
                return Err(bad("span needs integer start and end"));
            };
            if end <= start {
                return Err((
                    "bad_span",
                    format!("{at}.span.end must be greater than start"),
                ));
            }
            if end - start > SPAN_MAX {
                return Err((
                    "bad_span",
                    format!("{at}.span is at most {SPAN_MAX} characters"),
                ));
            }
            Some((start, end))
        }
    };
    let quote = match a.get("quote") {
        None | Some(Value::Null) => None,
        Some(Value::String(q)) if !q.trim().is_empty() && q.chars().count() <= SPAN_MAX => {
            Some(q.clone())
        }
        Some(_) => {
            return Err((
                "bad_quote",
                format!(
                    "{at}.quote must be 1..{SPAN_MAX} characters copied from the source message"
                ),
            ));
        }
    };
    if quote.is_some() && span.is_some() {
        return Err(bad("give quote or span, not both"));
    }
    let step = match a.get("stepId") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if is_step_id(s) => Some(s.clone()),
        Some(_) => return Err(bad("stepId must look like s12")),
    };
    let mut supersedes: Vec<String> = Vec::new();
    if let Some(list) = a.get("supersedes").and_then(Value::as_array) {
        for v in list {
            let id = v
                .as_str()
                .filter(|s| crate::core::channels::is_uuid(s))
                .ok_or_else(|| bad("supersedes must be uuids"))?
                .to_ascii_lowercase();
            if !supersedes.contains(&id) {
                supersedes.push(id);
            }
        }
    }
    if supersedes.len() > SUPERSEDES_MAX {
        return Err(bad(&format!(
            "supersedes takes at most {SUPERSEDES_MAX} ids"
        )));
    }
    let until = match a.get("until") {
        None | Some(Value::Null) => "standing".to_owned(),
        Some(Value::String(u)) if UNTILS.contains(&u.as_str()) => u.clone(),
        Some(_) => return Err(bad("until must be standing|answered")),
    };
    Ok(Add {
        kind,
        source,
        span,
        quote,
        label: label.to_owned(),
        step,
        supersedes,
        until,
    })
}

/// 본문의 글자 구간 [start, end). 범위를 벗어나면 `None`.
pub fn cut(body: &str, start: usize, end: usize) -> Option<String> {
    if end <= start {
        return None;
    }
    let n = body.chars().count();
    if end > n {
        return None;
    }
    Some(body.chars().skip(start).take(end - start).collect())
}

/// 견주기 꼴에서 멘션 하나를 나타내는 자리표.
const MENTION: char = '\u{FFFC}';

fn is_uuid_at(c: &[char], i: usize) -> bool {
    c.len() >= i + 37
        && c[i..i + 36]
            .iter()
            .all(|ch| ch.is_ascii_hexdigit() || *ch == '-')
        && c[i + 36] == '>'
}

/// 견주기 꼴 — (글자, 원문 글자 위치 [시작, 끝)) 열. 에이전트가 보는 글과 저장된 원문이 달라지는 두 가지를 같은 꼴로 편다:
/// - 멘션: 저장 토큰 `<@uuid>`(프롬프트에 이스케이프돼 실린 `&lt;@uuid>` 포함)과 표시 꼴 `@이름` 은 모두 자리표 하나.
///   이름·길이를 보지 않으므로 이름이 바뀌었거나 어떤 계정이든 같다.
/// - 빈칸: 줄바꿈을 포함한 빈칸 뭉치는 빈칸 하나(층이 글을 한 줄로 접어 싣는다). 앞뒤 빈칸은 뺀다.
fn norm(text: &str) -> Vec<(char, usize, usize)> {
    let c: Vec<char> = text.chars().collect();
    let mut out: Vec<(char, usize, usize)> = Vec::with_capacity(c.len());
    let mut i = 0;
    while i < c.len() {
        let lt = if c[i] == '<' {
            1
        } else if c[i..].starts_with(&['&', 'l', 't', ';']) {
            4
        } else {
            0
        };
        if lt > 0 && c.get(i + lt) == Some(&'@') && is_uuid_at(&c, i + lt + 1) {
            let end = i + lt + 1 + 37;
            out.push((MENTION, i, end));
            i = end;
        } else if c[i] == '@'
            && c.get(i + 1)
                .is_some_and(|n| n.is_alphanumeric() || *n == '_')
        {
            let mut end = i + 1;
            while end < c.len() && (c[end].is_alphanumeric() || matches!(c[end], '_' | '-' | '.')) {
                end += 1;
            }
            // 이름 끝의 문장부호(「@이름.」)는 이름이 아니다.
            while end > i + 2 && matches!(c[end - 1], '-' | '.') {
                end -= 1;
            }
            out.push((MENTION, i, end));
            i = end;
        } else if c[i].is_whitespace() {
            let start = i;
            while i < c.len() && c[i].is_whitespace() {
                i += 1;
            }
            if !out.is_empty() && i < c.len() {
                out.push((' ', start, i));
            }
        } else {
            out.push((c[i], i, i + 1));
            i += 1;
        }
    }
    out
}

fn find_norm(body: &[(char, usize, usize)], quote: &str) -> Result<(usize, usize), &'static str> {
    let q: Vec<char> = norm(quote).into_iter().map(|(ch, _, _)| ch).collect();
    if q.is_empty() || q.len() > body.len() {
        return Err("quote_not_found");
    }
    let mut hit: Option<usize> = None;
    for b in 0..=body.len() - q.len() {
        if body[b..b + q.len()]
            .iter()
            .map(|(ch, _, _)| ch)
            .eq(q.iter())
        {
            if hit.is_some() {
                return Err("quote_ambiguous");
            }
            hit = Some(b);
        }
    }
    hit.map(|b| (body[b].1, body[b + q.len() - 1].2))
        .ok_or("quote_not_found")
}

/// C2 — 옮긴 글자(`quote`)를 원문에서 찾아 글자 구간 [start, end) 으로 바꾼다. 견주기는 [`norm`] 꼴로 한다.
/// 한 곳에서만 찾혀야 한다 — 없으면 `quote_not_found`, 여러 곳이면 `quote_ambiguous`(더 길게 옮기라는 뜻), 구간이 상한을 넘으면 `bad_span`.
/// 옮긴 글자가 프롬프트 이스케이프(`&lt;`·`&amp;`)를 달고 왔을 수 있어, 그대로 못 찾으면 한 번 풀어서 다시 찾는다.
pub fn find_quote(body: &str, quote: &str) -> Result<(usize, usize), &'static str> {
    let nb = norm(body);
    let found = match find_norm(&nb, quote) {
        Err("quote_not_found") => {
            let plain = quote.replace("&lt;", "<").replace("&amp;", "&");
            if plain == quote {
                Err("quote_not_found")
            } else {
                find_norm(&nb, &plain)
            }
        }
        other => other,
    }?;
    if found.1 - found.0 > SPAN_MAX {
        return Err("bad_span");
    }
    Ok(found)
}

/// C2 — 구간의 끝이 저장된 멘션 토큰(`<@uuid>`) **가운데**에 걸렸는가. 좌표를 표시 글(`@이름`)에서 세어 올린 옛 줄의 흔적이다.
/// 읽을 때마다 모든 줄에 같은 검사를 한다(스레드를 가리지 않는다) — 걸리면 읽기가 `broken: true` 로 알린다.
pub fn cuts_mention(body: &str, start: usize, end: usize) -> bool {
    norm(body).iter().any(|(ch, a, b)| {
        *ch == MENTION && b - a > 36 && ((*a < start && start < *b) || (*a < end && end < *b))
    })
}

/// 구간을 정한다 — 없으면 글 전체(상한 안일 때만). 공백뿐인 구간은 받지 않는다.
fn resolve_span(body: &str, span: Option<(usize, usize)>) -> Result<(usize, usize), &'static str> {
    let n = body.chars().count();
    let (s, e) = match span {
        Some(v) => v,
        None if n == 0 => return Err("bad_span"),
        None if n > SPAN_MAX => return Err("span_required"),
        None => (0, n),
    };
    match cut(body, s, e) {
        Some(t) if !t.trim().is_empty() => Ok((s, e)),
        _ => Err("bad_span"),
    }
}

/// 계획판에서 끝났거나(done) 없는 단계 — 그 단계 범위의 줄은 빠진다. 계획판이 없으면 아무 단계도 빼지 않는다.
fn step_closed(doc: Option<&Value>, step: &str) -> bool {
    let Some(doc) = doc else { return false };
    let Some(steps) = doc.get("steps").and_then(Value::as_array) else {
        return false;
    };
    match steps
        .iter()
        .find(|s| s.get("id").and_then(Value::as_str) == Some(step))
    {
        None => true,
        Some(s) => s.get("state").and_then(Value::as_str) == Some("done"),
    }
}

/// 단계를 끝내거나 뺀 턴의 표지 — 소유자의 일이어도 계정 id 를 적는다(읽는 에이전트의 소유자는 다를 수 있다). 빈 칸은 옛 줄뿐이다.
fn closed_by(side: &Side) -> Option<String> {
    match side {
        Side::Off => None,
        _ => side
            .label()
            .filter(|l| !l.is_empty())
            .or_else(|| Some(turn_principal::UNKNOWN.to_owned())),
    }
}

/// 이 판에서 새로 끝나거나 빠진 단계의 줄에 누구의 일이었는지 적는다. 계획판 쓰기와 같은 거래에서 부른다.
/// 스레드 잠금을 먼저 잡는다 — 그 사이 올라오는 줄은 [`write`] 가 바뀐 계획판을 보고 표지를 단다.
pub(super) async fn mark_steps_closed(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    root: &str,
    before: Option<&Value>,
    after: &Value,
    side: &Side,
) -> sqlx::Result<()> {
    if matches!(side, Side::Off) {
        return Ok(());
    }
    sqlx::query(THREAD_LOCK_SQL)
        .bind(root)
        .execute(&mut **tx)
        .await?;
    let mut steps: Vec<String> = sqlx::query_scalar(LINE_STEPS_SQL)
        .bind(root)
        .fetch_all(&mut **tx)
        .await?;
    steps.retain(|s| step_closed(Some(after), s) && !step_closed(before, s));
    if steps.is_empty() {
        return Ok(());
    }
    sqlx::query(STEP_CLOSED_BY_SQL)
        .bind(root)
        .bind(&steps)
        .bind(closed_by(side))
        .execute(&mut **tx)
        .await?;
    Ok(())
}

fn step_known(doc: Option<&Value>, step: &str) -> bool {
    let Some(steps) = doc.and_then(|d| d.get("steps")).and_then(Value::as_array) else {
        return false;
    };
    steps
        .iter()
        .any(|s| s.get("id").and_then(Value::as_str) == Some(step))
}

pub(super) fn refused(code: &str) -> String {
    let msg = match code {
        "invalid_source" => {
            "sourceMessageId must be a live human message or a card a human answered (not a permission card or automation post)"
        }
        "source_outside" => {
            "the source must be in this thread or be the human message that opened this delegation upstream"
        }
        "source_hidden" => "the source author can no longer see that channel",
        "source_forbidden" => "you cannot see the channel of that source message",
        "span_required" => {
            "the source is long — give add.quote (characters copied from the source)"
        }
        "quote_not_found" => {
            "add.quote was not found in the source message — copy the characters exactly as written there"
        }
        "quote_ambiguous" => {
            "add.quote matches more than one place in the source message — copy a longer piece"
        }
        "bad_span" => "add.span is out of the source text or covers only whitespace",
        "unknown_step" => "add.stepId is not a step of this thread's plan",
        "unknown_supersedes" => "add.supersedes has an id that is not a decision of this thread",
        "already_superseded" => "add.supersedes has a decision that is already superseded",
        "supersede_not_newer" => {
            "add.supersedes can only replace decisions whose source is older than this source message"
        }
        "too_many" => {
            "this thread already has the maximum number of live decisions — supersede old ones"
        }
        _ => code,
    };
    err(code, msg)
}

fn internal() -> String {
    err("internal", "the write failed; it was not retried")
}

async fn plan_doc<'e, E: sqlx::PgExecutor<'e>>(ex: E, root: &str) -> sqlx::Result<Option<Value>> {
    let d: Option<String> = sqlx::query_scalar(PLAN_DOC_SQL)
        .bind(root)
        .fetch_optional(ex)
        .await?;
    Ok(d.and_then(|s| serde_json::from_str(&s).ok()))
}

/// 계정이 채널을 보는가([`crate::core::msg_read::channel_visible`] 와 같은 판정, 트랜잭션 안).
async fn sees(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    who: &str,
    channel: &str,
) -> sqlx::Result<bool> {
    let v: Option<bool> = sqlx::query_scalar(crate::core::msg_read::visible_sql())
        .bind(who)
        .bind(channel)
        .fetch_optional(&mut **tx)
        .await?;
    Ok(v != Some(false))
}

/// 쓰기 결과. `duplicate` 면 새 줄을 넣지 않고 겹치는 살아 있는 줄(`id`·`at`)을 돌려준 것이다(`superseded` 는 비어 있다).
#[derive(Debug, Clone)]
pub struct Wrote {
    pub id: String,
    pub at: String,
    pub superseded: Vec<String>,
    pub duplicate: bool,
}

pub(super) async fn write(
    w: &PgPool,
    me: &Account,
    root: &str,
    add: &Add,
    side: &Side,
) -> sqlx::Result<Result<Wrote, &'static str>> {
    let mut tx = w.begin().await?;
    sqlx::query(THREAD_LOCK_SQL)
        .bind(root)
        .execute(&mut *tx)
        .await?;
    let src: Option<(String, String, String, Option<String>, bool)> = sqlx::query_as(SOURCE_SQL)
        .bind(&add.source)
        .bind(root)
        .fetch_optional(&mut *tx)
        .await?;
    let Some((channel, author, body, edited_at, in_thread)) = src else {
        return Ok(Err("invalid_source"));
    };
    // 소유자 아닌 사람이 시킨 턴은 그 사람 말만 근거로 올린다.
    if matches!(side, Side::Others(_)) && !side.same(Some(&author)) {
        return Ok(Err(turn_principal::CODE));
    }
    let mark = matches!(side, Side::Unknown(_)).then_some(turn_principal::UNKNOWN);
    if !in_thread {
        let upper: Option<i32> = sqlx::query_scalar(UPPER_SQL)
            .bind(&add.source)
            .bind(root)
            .fetch_optional(&mut *tx)
            .await?;
        if upper.is_none() {
            return Ok(Err("source_outside"));
        }
    }
    if !sees(&mut tx, &author, &channel).await? {
        return Ok(Err("source_hidden"));
    }
    if !sees(&mut tx, &me.id, &channel).await? {
        return Ok(Err("source_forbidden"));
    }
    let span = match &add.quote {
        Some(q) => match find_quote(&body, q) {
            Ok(v) => Some(v),
            Err(c) => return Ok(Err(c)),
        },
        None => add.span,
    };
    let (s, e) = match resolve_span(&body, span) {
        Ok(v) => v,
        Err(c) => return Ok(Err(c)),
    };
    let mut step_mark = None;
    if let Some(step) = &add.step {
        let doc = plan_doc(&mut *tx, root).await?;
        if !step_known(doc.as_ref(), step) {
            return Ok(Err("unknown_step"));
        }
        // 이미 끝난 단계에 올리는 줄 — 누가 끝냈는지 모르니 그 까닭으로 빼지 않는다.
        if !matches!(side, Side::Off) && step_closed(doc.as_ref(), step) {
            step_mark = Some(turn_principal::UNKNOWN);
        }
    }
    if !add.supersedes.is_empty() {
        let old: Vec<(String, bool, bool)> = sqlx::query_as(LOCK_OLD_SQL)
            .bind(root)
            .bind(&add.supersedes)
            .bind(&add.source)
            .fetch_all(&mut *tx)
            .await?;
        if old.len() != add.supersedes.len() {
            return Ok(Err("unknown_supersedes"));
        }
        if old.iter().any(|(_, done, _)| *done) {
            return Ok(Err("already_superseded"));
        }
        if old.iter().any(|(_, _, not_newer)| *not_newer) {
            return Ok(Err("supersede_not_newer"));
        }
        if !matches!(side, Side::Off) {
            let speakers: Vec<(Option<String>, bool)> = sqlx::query_as(OLD_SPEAKERS_SQL)
                .bind(root)
                .bind(&add.supersedes)
                .fetch_all(&mut *tx)
                .await?;
            // 모르는 턴이 제 표지를 단 줄은 모르는 턴이 고쳐 쓸 수 있다.
            let ok = |(who, unknown): &(Option<String>, bool)| {
                side.may_replace(who.as_deref()) || (*unknown && mark.is_some())
            };
            if speakers.len() != add.supersedes.len() || !speakers.iter().all(ok) {
                return Ok(Err(turn_principal::CODE));
            }
        }
    }
    let dup: Option<(String, String)> = sqlx::query_as(DUPLICATE_SQL)
        .bind(root)
        .bind(&add.source)
        .bind(&add.kind)
        .bind(s as i32)
        .bind(e as i32)
        .bind(&add.supersedes)
        .bind(mark)
        .fetch_optional(&mut *tx)
        .await?;
    if let Some((id, at)) = dup {
        tx.rollback().await?;
        return Ok(Ok(Wrote {
            id,
            at,
            superseded: Vec::new(),
            duplicate: true,
        }));
    }
    let active: i64 = sqlx::query_scalar(ACTIVE_COUNT_SQL)
        .bind(root)
        .fetch_one(&mut *tx)
        .await?;
    if active - add.supersedes.len() as i64 >= ACTIVE_MAX {
        return Ok(Err("too_many"));
    }
    let (id, at): (String, String) = sqlx::query_as(INSERT_SQL)
        .bind(root)
        .bind(&add.kind)
        .bind(&add.source)
        .bind(s as i32)
        .bind(e as i32)
        .bind(edited_at)
        .bind(&add.label)
        .bind(add.step.as_deref())
        .bind(&me.id)
        .bind(&add.supersedes)
        .bind(&add.until)
        .bind(mark)
        .bind(step_mark)
        .fetch_one(&mut *tx)
        .await?;
    if !add.supersedes.is_empty() {
        sqlx::query(SUPERSEDE_SQL)
            .bind(&add.supersedes)
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Ok(Wrote {
        id,
        at,
        superseded: add.supersedes.clone(),
        duplicate: false,
    }))
}

/// 읽기 한 줄의 재료(LIST_SQL 한 행).
#[derive(Debug, Clone)]
pub struct Row {
    pub id: String,
    pub kind: String,
    pub source: String,
    pub span: (i32, i32),
    pub label: String,
    pub step: Option<String>,
    pub by: String,
    pub supersedes: Vec<String>,
    pub superseded_by: Option<String>,
    pub at: String,
    pub source_channel: String,
    pub source_author: String,
    pub source_body: String,
    pub source_deleted: bool,
    pub stale: bool,
    /// C3 — 수명.
    pub until: String,
    /// C3 — `answered` 줄에 답(올린 에이전트의 완료 보고)이 섰다.
    pub answered: bool,
    /// 시킨 사람을 모르는 턴이 올린 줄의 표지.
    pub asker_side: Option<String>,
    /// 읽는 에이전트의 소유자가 아닌 쪽의 일에서 그 단계를 끝냈으면 그 표지([`read_rows`] 가 견준다). 가르지 않는 읽기에서는 비운다.
    pub step_closed_by: Option<String>,
}

impl Row {
    /// 단계가 끝나 이 줄을 빼는가 — 말한 이가 아닌 다른 사람의 일에서 끝낸 단계면 줄을 남긴다.
    fn step_over(&self, doc: Option<&Value>) -> bool {
        self.step.as_deref().is_some_and(|s| step_closed(doc, s))
            && self
                .step_closed_by
                .as_ref()
                .is_none_or(|b| *b == self.source_author)
    }
}

/// 읽기 결과 — 실을 줄과 빠진 수. `visible` 은 읽는 계정이 근거 채널을 보는지(채널 id → 참/거짓).
pub fn render(
    rows: &[Row],
    doc: Option<&Value>,
    include_superseded: bool,
    visible: &dyn Fn(&str) -> bool,
) -> Value {
    let (mut superseded, mut step_done, mut gone, mut answered) = (0, 0, 0, 0);
    let mut out = Vec::new();
    for r in rows {
        if r.superseded_by.is_some() && !include_superseded {
            superseded += 1;
            continue;
        }
        if r.step_over(doc) && !include_superseded {
            step_done += 1;
            continue;
        }
        if r.source_deleted {
            gone += 1;
            continue;
        }
        if r.answered && !include_superseded {
            answered += 1;
            continue;
        }
        let mut o = Map::new();
        o.insert("id".into(), json!(r.id));
        o.insert("kind".into(), json!(r.kind));
        o.insert("sourceMessageId".into(), json!(r.source));
        o.insert("span".into(), json!({ "start": r.span.0, "end": r.span.1 }));
        if visible(&r.source_channel) {
            o.insert("label".into(), json!(r.label));
            o.insert("sourceAuthorId".into(), json!(r.source_author));
            // s108 — 비밀 꼴은 근거 글 전체에서 찾아 가린 뒤 구간을 잘라 온다(경계에 걸린 값 조각도 가린다).
            match crate::core::secret_mask::mask_span(
                &r.source_body,
                r.span.0 as usize,
                r.span.1 as usize,
            ) {
                Some(t) => {
                    o.insert("text".into(), json!(t));
                }
                None => {
                    o.insert("text".into(), Value::Null);
                    o.insert("stale".into(), json!(true));
                }
            }
            if r.stale {
                o.insert("stale".into(), json!(true));
            }
            if cuts_mention(&r.source_body, r.span.0 as usize, r.span.1 as usize) {
                o.insert("broken".into(), json!(true));
            }
        } else {
            // security n1 — 근거 채널을 못 보면 이름표·작성자도 싣지 않는다.
            o.insert("text".into(), Value::Null);
            o.insert("hidden".into(), json!(true));
        }
        if let Some(s) = &r.step {
            o.insert("stepId".into(), json!(s));
        }
        if r.until != "standing" {
            o.insert("until".into(), json!(r.until));
            if r.answered {
                o.insert("answered".into(), json!(true));
            }
        }
        if !r.supersedes.is_empty() {
            o.insert("supersedes".into(), json!(r.supersedes));
        }
        if let Some(s) = &r.superseded_by {
            o.insert("supersededBy".into(), json!(s));
        }
        if let Some(s) = &r.asker_side {
            o.insert("askerSide".into(), json!(s));
        }
        o.insert("by".into(), json!(r.by));
        o.insert("at".into(), json!(r.at));
        out.push(Value::Object(o));
    }
    json!({
        "decisions": out,
        "omitted": { "superseded": superseded, "stepDone": step_done, "sourceDeleted": gone, "answered": answered },
    })
}

/// `split` 이면 답이 섰는지는 그 줄의 말한 이가 시킨 일로만, 단계가 끝났는지는 말한 이나 읽는 에이전트 `me` 의 소유자의 일로만 센다.
async fn read_rows(read: &PgPool, me: &str, root: &str, split: bool) -> sqlx::Result<Vec<Row>> {
    use sqlx::Row as _;
    // 칸이 튜플 상한(16)을 넘어 자리 번호로 읽는다 — 순서는 [`LIST_SQL`] 의 select 와 같다.
    let rows = sqlx::query(LIST_SQL).bind(root).fetch_all(read).await?;
    let owner = if split {
        turn_principal::owner_of(read, me).await?
    } else {
        None
    };
    rows.iter()
        .map(|r| {
            Ok(Row {
                id: r.try_get(0)?,
                kind: r.try_get(1)?,
                source: r.try_get(2)?,
                span: (r.try_get(3)?, r.try_get(4)?),
                label: r.try_get(5)?,
                step: r.try_get(6)?,
                by: r.try_get(7)?,
                supersedes: r.try_get(8)?,
                superseded_by: r.try_get(9)?,
                at: r.try_get(10)?,
                source_channel: r.try_get(11)?,
                source_author: r.try_get(12)?,
                source_body: r.try_get(13)?,
                source_deleted: r.try_get(14)?,
                stale: r.try_get(15)?,
                until: r.try_get(16)?,
                answered: r.try_get(if split { 19 } else { 17 })?,
                asker_side: r.try_get(18)?,
                step_closed_by: r
                    .try_get::<Option<String>, _>(20)?
                    .filter(|b| split && owner.as_ref() != Some(b)),
            })
        })
        .collect()
}

/// `thread.decision` 답. `write` 가 없으면 쓰기는 `unavailable`(쓰기 역할 GRANT 가 없다).
pub async fn answer(
    read: &PgPool,
    write_pool: Option<&PgPool>,
    me: &Account,
    args: &Value,
    side: &Side,
) -> Option<String> {
    answer_for(read, write_pool, me, args, &[], side).await
}

/// [`answer`] — 읽기에서 근거 채널을 `askers` 도 모두 볼 때만 글자를 싣는다. 이 스레드를 보는지는 부르는 쪽이 먼저 본다.
pub async fn answer_for(
    read: &PgPool,
    write_pool: Option<&PgPool>,
    me: &Account,
    args: &Value,
    askers: &[String],
    side: &Side,
) -> Option<String> {
    let parsed = match parse(args) {
        Ok(a) => a,
        Err((code, m)) => return Some(err(code, &m)),
    };
    if me.kind != "agent" {
        return Some(err(
            "agents_only",
            "the decision ledger is written and read by agents",
        ));
    }
    let root = match &parsed {
        Args::Read { root, .. } | Args::Write { root, .. } => root.clone(),
    };
    let channel = match super::plan_write::gate(read, me, &root).await? {
        Ok(c) => c,
        Err(t) => return Some(t),
    };
    match parsed {
        Args::Write { add, .. } => {
            let Some(w) = write_pool else {
                return Some(err(
                    "unavailable",
                    "the decision ledger is not writable on this server (missing grants)",
                ));
            };
            Some(match write(w, me, &root, &add, side).await {
                Err(_) => internal(),
                Ok(Err(code)) => refused(code),
                Ok(Ok(Wrote {
                    id,
                    at,
                    superseded,
                    duplicate,
                })) => {
                    let mut v = json!({ "ok": true, "id": id, "at": at, "superseded": superseded, "channelId": channel });
                    if duplicate {
                        v["duplicate"] = json!(true);
                    }
                    text_result(&v.to_string())
                }
            })
        }
        Args::Read {
            include_superseded, ..
        } => {
            let mut v = read_seen_by(read, &me.id, askers, &root, include_superseded, side).await?;
            mark_reference(&mut v, side);
            Some(text_result(&v.to_string()))
        }
    }
}

/// 그 줄이 이 턴을 시킨 사람의 것인가. 글자 없이 수만 세는 줄(`hidden`)은 참이다.
pub fn is_own(row: &Value, side: &Side) -> bool {
    if !side.splits() || row.get("hidden").and_then(Value::as_bool) == Some(true) {
        return true;
    }
    row.get("askerSide").is_none() && side.same(row.get("sourceAuthorId").and_then(Value::as_str))
}

/// 다른 사람 말이 근거인 줄에 `reference: true` 를 단다 — 가르지 않는 턴이면 그대로다.
fn mark_reference(read: &mut Value, side: &Side) {
    for r in read
        .get_mut("decisions")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if !is_own(r, side) {
            r["reference"] = json!(true);
        }
    }
}

/// 읽기 — `me_id` 가 근거 채널을 볼 때만 글자를 싣는다(`render`). 스레드 가시성 검사는 부르는 쪽 몫이다
/// (`answer` 는 `plan_write::gate`, EC6 `turn.context` 는 메모·계획판 읽기가 먼저 본다). DB 오류면 `None`.
pub async fn read_for(
    read: &PgPool,
    me_id: &str,
    root: &str,
    include_superseded: bool,
    side: &Side,
) -> Option<Value> {
    read_seen_by(read, me_id, &[], root, include_superseded, side).await
}

async fn read_seen_by(
    read: &PgPool,
    me_id: &str,
    askers: &[String],
    root: &str,
    include_superseded: bool,
    side: &Side,
) -> Option<Value> {
    let own = read_one(read, me_id, askers, root, include_superseded, side).await?;
    // C7 — 이어 온 스레드면 앞 스레드의 **살아 있는** 줄을 참조로 합친다(뒤집힌 줄은 그 스레드에서 읽는다).
    let mut parents = Vec::new();
    for p in super::thread_chain::ancestors(read, root).await {
        if let Some(v) = read_one(read, me_id, askers, &p, false, side).await {
            parents.push((p, v));
        }
    }
    Some(super::thread_chain::merge(own, "decisions", &parents))
}

/// 한 스레드의 읽기(상속 없이).
async fn read_one(
    read: &PgPool,
    me_id: &str,
    askers: &[String],
    root: &str,
    include_superseded: bool,
    side: &Side,
) -> Option<Value> {
    let split = turn_principal::shared(read, me_id, root, side).await.ok()?;
    let rows = read_rows(read, me_id, root, split).await.ok()?;
    let doc = plan_doc(read, root).await.ok()?;
    let mut seen: std::collections::HashMap<String, bool> = Default::default();
    for r in &rows {
        if !seen.contains_key(&r.source_channel) {
            let v = crate::core::msg_read::channel_visible(read, me_id, &r.source_channel)
                .await
                .ok()?
                && crate::core::principal_read::all_see(read, askers, &r.source_channel)
                    .await
                    .ok()?;
            seen.insert(r.source_channel.clone(), v);
        }
    }
    Some(render(&rows, doc.as_ref(), include_superseded, &|c| {
        seen.get(c).copied().unwrap_or(false)
    }))
}

#[cfg(test)]
#[path = "thread_decision_tests.rs"]
mod tests;
