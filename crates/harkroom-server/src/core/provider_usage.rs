//! 내 기기들의 AI 구독 사용량 — 기기가 올린 값을 받아 적고(`usage.report`), **본인에게만** 보여 준다(표 `provider_usage`, migration 340·341·343).
//!
//! 받기
//! - 기기 id 는 인증된 연결에서만 얻는다. 본문의 기기·주인 id 는 읽지 않는다. 그 기기 주인의 풀이고 그 기기에 있다고 적힌
//!   풀(`credential_presence`)에만 쓴다. 폐기됐거나 「사용량 올리기」를 끈 기기의 값은 받지 않는다.
//! - 공용 프레임 줄에 싣지 않는다. 허브가 크기([`MAX_FRAME_BYTES`])를 본 뒤 [`Lane`] 에 **기기마다 마지막 것 하나**만 두고, 일꾼이
//!   기기마다 [`MIN_GAP`] 에 한 번 처리한다. 보고는 언제나 그때의 전체 모습이라 앞 것을 덮어도 잃는 것이 없다.
//! - 허용한 칸만 골라 새로 만든다([`parse`]). 기기가 보낸 값은 꾸밀 수 있다 — **화면 표시에만 쓰고 계정 고르기·권한 판단에 쓰지 않는다.**
//! - 비교용 값은 서버 키로 한 번 더 섞어 저장한다([`same_key`]). 받은 값은 저장도 로그도 하지 않는다. 앱에는 묶음 번호만 준다.
//!
//! 올리기 전 안내
//! - 안내를 확인한 사람(`provider_usage_notice`)의 기기만 올린다. 확인 전에는 기기에 꺼짐을 알리고([`tell_device`]) 보고가 와도 저장하지
//!   않는다([`DEVICE_SQL`]). 확인은 본인의 로그인 세션만 적는다([`confirm_notice`]).
//! - 「확인 전」은 이 서버에서 기능이 켜졌을 때만 앱에 알린다 — 꺼진 서버에서는 확인해도 시작되는 것이 없다.
//!
//! 보기·끄기
//! - 사람이 로그인한 세션만 받는다. 에이전트·기기 토큰은 403 이고 MCP 도구는 없다. 관리자 예외도 없다 — SQL 이 매번 기기 주인 =
//!   풀 주인 = 나를 본다.
//!
//! 새로고침은 [`refresh`] 가 맡는다.
//!
//! 이름(팀 이름·메일)은 이 표에 암호문으로만 두고([`label`]) 본인 응답에서만 푼다. 서버 키가 없으면 저장하지 않는다. 로그·감사·이벤트에는 싣지 않고, DB 오류는 종류만 적는다.
pub mod label;
pub mod refresh;

use super::exec_credential::pool_name_ok;
use super::operator::OperatorCore;
use super::operator_frames::hmac_sha256;
use super::operator_hub::{OperatorHub, iso_from_ms};
use crate::auth::{Account, Auth};
use crate::directory::{internal, json_err};
use crate::lists::is_zod_uuid;
use crate::write::{AuditEntry, Body, emit_event, read_body, record_audit};
use crate::writes_settings::ip_of;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Map, Value, json};
use sqlx::PgPool;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;

/// 프레임 하나의 상한. JSON 을 풀기 전에 본다.
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_POOLS: usize = 16;
/// 보고 하나의 상한이자, 한 기기의 풀 하나에 저장해 두는 계정 수의 상한([`store`]).
pub const MAX_ACCOUNTS: usize = 32;
pub const MAX_MODELS: usize = 8;
pub const MAX_LABEL_CHARS: usize = 120;
const MAX_MODEL_CHARS: usize = 60;
/// 한 기기의 보고를 이 간격에 하나만 처리한다.
pub const MIN_GAP: Duration = Duration::from_secs(10);
/// 보관 — 읽은 때부터 7일. 아래 SQL 들의 `interval '7 days'` 와 같다.
pub const KEEP_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// 초기화 시각으로 받아 주는 가장 먼 앞날.
const RESET_AHEAD_MS: i64 = 400 * 24 * 60 * 60 * 1000;
/// 2020-01-01 — 이보다 앞선 시각은 값이 아니다.
const EPOCH_FLOOR_MS: i64 = 1_577_836_800_000;

/// 쓰기 역할에 있어야 하는 권한. 오퍼레이터 코어 묶음에는 넣지 않는다 — 없으면 이 기능만 꺼진다.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("provider_usage", "SELECT"),
    ("provider_usage", "INSERT"),
    ("provider_usage", "UPDATE"),
    ("provider_usage", "DELETE"),
    ("provider_usage_notice", "SELECT"),
    ("provider_usage_notice", "INSERT"),
    ("credential_presence", "SELECT"),
    ("exec_credential", "SELECT"),
    ("operator", "SELECT"),
    ("operator", "UPDATE"),
    ("event_outbox", "INSERT"),
];

// ---- 전용 줄 ----

#[derive(Default)]
struct LaneState {
    open: bool,
    pending: HashMap<String, Map<String, Value>>,
}

/// 기기마다 마지막 보고 하나만 드는 칸. 쌓이는 것은 붙어 있는 기기 수 × [`MAX_FRAME_BYTES`] 를 넘지 않는다.
#[derive(Clone, Default)]
pub struct Lane(Arc<(Mutex<LaneState>, tokio::sync::Notify)>);

impl Lane {
    fn state(&self) -> std::sync::MutexGuard<'_, LaneState> {
        self.0.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    /// 일꾼이 받기 시작한다. 그 전(권한 없음 등)에 온 것은 버린다.
    pub fn open(&self) {
        self.state().open = true;
    }
    /// 이 서버에서 이 기능이 켜졌는가 — 권한을 확인하고 일꾼이 떴다.
    pub fn is_open(&self) -> bool {
        self.state().open
    }
    pub fn put(&self, operator_id: &str, mut frame: Map<String, Value>) {
        let mut s = self.state();
        if s.open {
            // 덮이는 보고가 새로고침의 답이었으면 번호를 잇는다 — 뒤의 보고는 그보다 새 모습이다.
            if !frame.contains_key(refresh::ANSWER)
                && let Some(n) = s
                    .pending
                    .get_mut(operator_id)
                    .and_then(|old| old.remove(refresh::ANSWER))
            {
                frame.insert(refresh::ANSWER.to_owned(), n);
            }
            s.pending.insert(operator_id.to_owned(), frame);
            self.0.1.notify_one();
        }
    }
    /// 지금 처리해도 되는 것 하나. 없으면 다음 것까지 기다릴 시간(아무것도 없으면 None).
    fn take(
        &self,
        last: &HashMap<String, Instant>,
        now: Instant,
    ) -> Result<(String, Map<String, Value>), Option<Duration>> {
        let mut s = self.state();
        let wait = |id: &String| {
            last.get(id).map_or(Duration::ZERO, |t| {
                (*t + MIN_GAP).saturating_duration_since(now)
            })
        };
        let next = s.pending.keys().map(|id| (wait(id), id.clone())).min();
        match next {
            None => Err(None),
            Some((w, _)) if !w.is_zero() => Err(Some(w)),
            Some((_, id)) => {
                let f = s.pending.remove(&id).unwrap_or_default();
                Ok((id, f))
            }
        }
    }
}

/// 너무 큰 `usage.report` 인가 — 나무를 짓지 않고 `type` 만 훑는다. 다른 프레임(화면 바이트 등)은 커도 된다.
pub fn oversized(raw: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Peek<'a> {
        #[serde(rename = "type", borrow)]
        ty: std::borrow::Cow<'a, str>,
    }
    raw.len() > MAX_FRAME_BYTES
        && serde_json::from_str::<Peek>(raw).is_ok_and(|p| p.ty == "usage.report")
}

// ---- 읽어 들이기(순수) ----

#[derive(Debug, Clone, PartialEq)]
pub struct AccountReport {
    pub account: String,
    pub label: Option<String>,
    /// 기기가 보낸 비교용 값 — 섞기 전. `Debug` 로 찍지 않는다.
    pub same_as: Option<Secretish>,
    pub limits: Value,
    pub read_at_ms: Option<i64>,
    pub failure: Option<&'static str>,
}

/// 로그에 찍히면 안 되는 글자.
#[derive(Clone, PartialEq)]
pub struct Secretish(String);
impl std::fmt::Debug for Secretish {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("…")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoolReport {
    pub harness: String,
    pub pool: String,
    /// 그 풀의 계정을 끝까지 읽었다 — 이때만 목록에 없는 계정을 지운다.
    pub complete: bool,
    pub accounts: Vec<AccountReport>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Report {
    /// 기기에서 껐다 — 그 기기의 값을 모두 지운다.
    Off,
    Pools(Vec<PoolReport>),
}

/// 이름을 다듬는다 — 제어 문자, 방향을 바꾸는 문자, 보이지 않는 문자를 빼고 `max` 자에서 자른다.
pub fn clean_text(s: &str, max: usize) -> Option<String> {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{61C}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}')
    };
    // 상한보다 훨씬 긴 글은 끝까지 훑지 않는다.
    let t: String = s.chars().take(max * 4).filter(|c| !hidden(*c)).collect();
    let t: String = t.trim().chars().take(max).collect();
    let t = t.trim_end();
    (!t.is_empty()).then(|| t.to_owned())
}

fn account_ref_ok(s: &str) -> bool {
    (1..=64).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// 실패 까닭은 정해진 낱말만. 모르는 글은 `other` — 원문은 남기지 않는다.
pub fn failure_word(v: Option<&Value>) -> Option<&'static str> {
    Some(match v? {
        Value::Null => return None,
        Value::String(s) => match s.as_str() {
            "" => return None,
            "signed_out" | "unauthorized" | "no-credentials" => "signed_out",
            "rate_limited" | "http-429" => "rate_limited",
            "timeout" => "timeout",
            "network" => "network",
            "unsupported" => "unsupported",
            _ => "other",
        },
        _ => "other",
    })
}

fn ms(v: Option<&Value>) -> Option<i64> {
    let f = v?.as_f64()?;
    (f >= EPOCH_FLOOR_MS as f64 && f < 9.0e15).then_some(f as i64)
}

fn window(v: Option<&Value>, now_ms: i64) -> Option<Map<String, Value>> {
    let o = v?.as_object()?;
    let pct = o.get("usedPercent")?.as_f64()?.clamp(0.0, 100.0);
    let resets = ms(o.get("resetsAtMs")).filter(|t| *t <= now_ms + RESET_AHEAD_MS);
    let mut m = Map::new();
    m.insert("usedPercent".into(), json!((pct * 10.0).round() / 10.0));
    m.insert("resetsAtMs".into(), json!(resets));
    Some(m)
}

fn limits(o: &Map<String, Value>, now_ms: i64) -> Value {
    let mut out = Map::new();
    for k in ["session", "weekly"] {
        if let Some(w) = window(o.get(k), now_ms) {
            out.insert(k.into(), Value::Object(w));
        }
    }
    let models: Vec<Value> = o
        .get("modelWeekly")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(MAX_MODELS)
        .filter_map(|m| {
            let label = clean_text(m.get("label")?.as_str()?, MAX_MODEL_CHARS)?;
            let mut w = window(m.get("window"), now_ms)?;
            w.insert("label".into(), json!(label));
            Some(Value::Object(w))
        })
        .collect();
    if !models.is_empty() {
        out.insert("modelWeekly".into(), Value::Array(models));
    }
    Value::Object(out)
}

fn account(v: &Value, now_ms: i64) -> Option<AccountReport> {
    let o = v.as_object()?;
    let account = o
        .get("account")?
        .as_str()
        .filter(|s| account_ref_ok(s))?
        .to_owned();
    // 앞날의 시각은 서버 시각으로 자른다 — 그러지 않으면 7일이 늘어난다.
    let read_at_ms = ms(o.get("readAtMs")).map(|t| t.min(now_ms));
    Some(AccountReport {
        account,
        label: o
            .get("label")
            .and_then(Value::as_str)
            .and_then(|s| clean_text(s, MAX_LABEL_CHARS)),
        same_as: o
            .get("sameAs")
            .and_then(Value::as_str)
            .filter(|s| {
                (16..=64).contains(&s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
            .map(|s| Secretish(s.to_owned())),
        // 읽은 적이 없으면 값도 없다.
        limits: match read_at_ms {
            Some(_) => limits(o, now_ms),
            None => json!({}),
        },
        read_at_ms,
        failure: failure_word(o.get("error")),
    })
}

/// 프레임 → 허용한 칸만 담은 보고. 모양이 틀린 것은 그 조각만 버리고, 그 풀은 「끝까지 읽음」으로 치지 않는다.
pub fn parse(frame: &Map<String, Value>, now_ms: i64) -> Option<Report> {
    if frame.get("enabled") == Some(&Value::Bool(false)) {
        return Some(Report::Off);
    }
    let mut seen = HashSet::new();
    let mut pools = vec![];
    for p in frame.get("pools")?.as_array()?.iter().take(MAX_POOLS) {
        let text = |k: &str| p.get(k).and_then(Value::as_str);
        let (Some(harness), Some(pool)) = (
            text("harness")
                .filter(|h| super::agent_exec_credential::POOL_ANSWER_HARNESSES.contains(h)),
            text("pool").filter(|n| pool_name_ok(n)),
        ) else {
            continue;
        };
        if !seen.insert((harness.to_owned(), pool.to_owned())) {
            continue;
        }
        let Some(list) = p.get("accounts").and_then(Value::as_array) else {
            continue;
        };
        let mut names = HashSet::new();
        let accounts: Vec<AccountReport> = list
            .iter()
            .take(MAX_ACCOUNTS)
            .filter_map(|a| account(a, now_ms))
            .filter(|a| names.insert(a.account.clone()))
            .collect();
        pools.push(PoolReport {
            harness: harness.to_owned(),
            pool: pool.to_owned(),
            complete: p.get("complete") == Some(&Value::Bool(true)) && accounts.len() == list.len(),
            accounts,
        });
    }
    Some(Report::Pools(pools))
}

/// 비교용 값을 서버 키로 한 번 더 섞는다. 용도 이름·주인·공급자가 함께 들어가 다른 사용자·다른 서버의 값과 맞댈 수 없다.
/// 키가 없으면 비운다.
pub fn same_key(key: Option<&[u8; 32]>, owner: &str, harness: &str, value: &str) -> Option<String> {
    let msg = format!("harkroom provider usage same account v1\0{owner}\0{harness}\0{value}");
    Some(hex::encode(hmac_sha256(key?, msg.as_bytes())))
}

// ---- 적기 ----

/// 표에 적는 한 줄(견주는 칸). `label` 은 푼 이름이다 — 암호문은 봉할 때마다 달라 견줄 수 없다.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    label: Option<String>,
    same_key: Option<String>,
    limits: Value,
    failure: Option<String>,
    read_at_ms: Option<i64>,
    ignore_until_ms: Option<i64>,
    first_seen_ms: i64,
}

/// 앞 줄과 새 보고 → 적을 줄(순수). `None` 이면 두지 않는다(읽은 지 7일이 지났다).
fn next_row(
    old: Option<&Row>,
    new: &AccountReport,
    same: Option<String>,
    now_ms: i64,
) -> Option<Row> {
    let mut ignore = old.and_then(|o| o.ignore_until_ms);
    // 비교용 값이 비어 오면 앞의 값을 남긴다 — 비우면 그다음에 온 다른 계정을 알아채지 못한다.
    let same = same.or_else(|| old.and_then(|o| o.same_key.clone()));
    // 같은 자리에 다른 계정이 로그인했다 — 앞 계정에서 읽은 값까지는 새 계정 값으로 받지 않는다.
    let switched =
        old.is_some_and(|o| o.same_key.is_some() && same.is_some() && o.same_key != same);
    if switched {
        ignore = ignore.max(old.and_then(|o| o.read_at_ms));
    }
    let read = new.read_at_ms.filter(|t| ignore.is_none_or(|i| *t > i));
    if read.is_some_and(|t| t <= now_ms - KEEP_MS) {
        return None;
    }
    // 못 읽은 채로 이어지는 동안만 처음 받은 때를 잇는다. 읽힌 적이 있다가 비었거나 계정이 바뀌었으면 지금부터 센다.
    let first_seen_ms = match old {
        Some(o) if !switched && (o.read_at_ms.is_none() || read.is_some()) => o.first_seen_ms,
        _ => now_ms,
    };
    if read.is_none() && first_seen_ms <= now_ms - KEEP_MS {
        // 7일 동안 한 번도 못 읽었다 — 이름을 비운 빈 줄만 둔다. 줄째 지우면 다음 보고가 7일을 새로 시작한다.
        return Some(Row {
            label: None,
            same_key: None,
            limits: json!({}),
            failure: None,
            read_at_ms: None,
            ignore_until_ms: ignore,
            first_seen_ms,
        });
    }
    Some(Row {
        label: new.label.clone(),
        same_key: same,
        limits: if read.is_some() {
            new.limits.clone()
        } else {
            json!({})
        },
        failure: new.failure.map(str::to_owned),
        read_at_ms: read,
        ignore_until_ms: ignore,
        first_seen_ms,
    })
}

macro_rules! ms_of {
    ($col:literal) => {
        concat!("(extract(epoch from ", $col, ") * 1000)::bigint")
    };
}

/// 폐기·끄기와 겹치지 않게 기기 줄을 잡는다. `operator` 줄의 고침과 서로 기다린다 — 먼저 끄면 여기서 걸리고, 먼저 적으면 뒤에 오는
/// 끄기의 트리거가 그 줄까지 지운다. 같은 기기의 저장끼리도 기다려야(`for share` 로는 안 된다) 계정 수를 세고 적는 사이가 비지 않는다.
///
/// 주인이 안내를 확인하기 전이면 줄이 없다 — 켜진 기기의 보고도 저장하지 않는다.
const DEVICE_SQL: &str = "select owner_account_id::text from operator o \
     where id = $1::uuid and revoked_at is null and usage_upload and owner_account_id is not null \
       and exists (select 1 from provider_usage_notice n where n.account_id = o.owner_account_id) \
       for no key update of o";

/// 그 기기 주인의 풀이고 그 기기에 있다고 적힌 풀만.
const POOL_SQL: &str = "select c.id::text from exec_credential c \
       join credential_presence p on p.credential_id = c.id and p.operator_id = $1::uuid \
      where c.kind = 'pool' and c.owner_account_id = $2::uuid and c.pool_harness = $3 and c.pool_name = $4";

const OLD_SQL: &str = concat!(
    "select account_ref, label_sealed, same_key, limits::text, failure, ",
    ms_of!("read_at"),
    ", ",
    ms_of!("ignore_read_until"),
    ", ",
    ms_of!("first_seen_at"),
    " from provider_usage where credential_id = $1::uuid and operator_id = $2::uuid"
);

const PUT_SQL: &str = "insert into provider_usage \
       (credential_id, operator_id, account_ref, label_sealed, same_key, limits, failure, read_at, ignore_read_until, first_seen_at, reported_at) \
     values ($1::uuid, $2::uuid, $3, $4, $5, $6::jsonb, $7, to_timestamp($8::bigint / 1000.0), to_timestamp($9::bigint / 1000.0), \
             to_timestamp($10::bigint / 1000.0), now()) \
     on conflict (credential_id, operator_id, account_ref) do update \
       set label_sealed = excluded.label_sealed, same_key = excluded.same_key, limits = excluded.limits, failure = excluded.failure, \
           read_at = excluded.read_at, ignore_read_until = excluded.ignore_read_until, first_seen_at = excluded.first_seen_at, \
           reported_at = now()";

const DROP_ONE_SQL: &str = "delete from provider_usage \
     where credential_id = $1::uuid and operator_id = $2::uuid and account_ref = $3";

type OldRow = (
    String,
    Option<Vec<u8>>,
    Option<String>,
    String,
    Option<String>,
    Option<i64>,
    Option<i64>,
    i64,
);

/// 보고 하나를 적는다. 보이는 값이 바뀌었으면 같은 트랜잭션에서 주인에게 「바뀜」을 알리고 참을 돌려준다.
pub async fn store(
    pool: &PgPool,
    operator_id: &str,
    report: &Report,
    key: Option<&[u8; 32]>,
    now_ms: i64,
) -> Result<bool, sqlx::Error> {
    if !super::msg_read::is_uuid(operator_id) {
        return Ok(false);
    }
    let mut tx = pool.begin().await?;
    let owner: Option<String> = sqlx::query_scalar(DEVICE_SQL)
        .bind(operator_id)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(owner) = owner else {
        return Ok(false);
    };
    let mut changed = false;
    match report {
        Report::Off => {
            changed = sqlx::query("delete from provider_usage where operator_id = $1::uuid")
                .bind(operator_id)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                > 0;
        }
        Report::Pools(pools) => {
            for p in pools {
                let id: Option<String> = sqlx::query_scalar(POOL_SQL)
                    .bind(operator_id)
                    .bind(&owner)
                    .bind(&p.harness)
                    .bind(&p.pool)
                    .fetch_optional(&mut *tx)
                    .await?;
                let Some(id) = id else { continue };
                let rows: Vec<OldRow> = sqlx::query_as(OLD_SQL)
                    .bind(&id)
                    .bind(operator_id)
                    .fetch_all(&mut *tx)
                    .await?;
                let mut old: HashMap<String, Row> = rows
                    .into_iter()
                    .map(|r| {
                        let row = Row {
                            label: open_label(
                                key,
                                label::Place::new(&id, operator_id, &r.0),
                                r.1.as_deref(),
                            ),
                            same_key: r.2,
                            limits: serde_json::from_str(&r.3).unwrap_or(Value::Null),
                            failure: r.4,
                            read_at_ms: r.5,
                            ignore_until_ms: r.6,
                            first_seen_ms: r.7,
                        };
                        (r.0, row)
                    })
                    .collect();
                // 끝까지 읽은 목록에 없는 계정만 지운다 — 잠시 못 읽은 것을 빠진 것으로 보지 않는다. 새 계정의 자리가 나도록 먼저 지운다.
                if p.complete {
                    let listed: HashSet<&str> =
                        p.accounts.iter().map(|a| a.account.as_str()).collect();
                    let gone: Vec<String> = old
                        .keys()
                        .filter(|k| !listed.contains(k.as_str()))
                        .cloned()
                        .collect();
                    for g in gone {
                        old.remove(&g);
                        changed = true;
                        sqlx::query(DROP_ONE_SQL)
                            .bind(&id)
                            .bind(operator_id)
                            .bind(&g)
                            .execute(&mut *tx)
                            .await?;
                    }
                }
                let mut held = old.len();
                for a in &p.accounts {
                    let same = a
                        .same_as
                        .as_ref()
                        .and_then(|s| same_key(key, &owner, &p.harness, &s.0));
                    let before = old.remove(&a.account);
                    let row = next_row(before.as_ref(), a, same, now_ms).map(|mut row| {
                        // 봉하지 못하면(키 없음) 이름 없이 적는다. 견주는 값도 같이 비워야 보고마다 「바뀜」이 되지 않는다.
                        let sealed = key.zip(row.label.as_deref()).and_then(|(k, n)| {
                            label::seal(k, label::Place::new(&id, operator_id, &a.account), n)
                        });
                        if sealed.is_none() {
                            row.label = None;
                        }
                        (row, sealed)
                    });
                    let Some((row, sealed)) = row else {
                        if before.is_some() {
                            changed = true;
                            held -= 1;
                            sqlx::query(DROP_ONE_SQL)
                                .bind(&id)
                                .bind(operator_id)
                                .bind(&a.account)
                                .execute(&mut *tx)
                                .await?;
                        }
                        continue;
                    };
                    if before.is_none() {
                        // 상한은 이미 저장된 줄까지 센다. 있던 계정의 갱신은 언제나 받는다.
                        if held >= MAX_ACCOUNTS {
                            continue;
                        }
                        held += 1;
                    }
                    changed |= before.as_ref() != Some(&row);
                    sqlx::query(PUT_SQL)
                        .bind(&id)
                        .bind(operator_id)
                        .bind(&a.account)
                        .bind(&sealed)
                        .bind(&row.same_key)
                        .bind(row.limits.to_string())
                        .bind(&row.failure)
                        .bind(row.read_at_ms)
                        .bind(row.ignore_until_ms)
                        .bind(row.first_seen_ms)
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }
    }
    if changed {
        emit_event(&mut tx, &changed_event(operator_id, &owner, false)).await?;
    }
    tx.commit().await?;
    Ok(changed)
}

/// 저장된 이름을 푼다. 키가 없거나 열리지 않으면 빈 이름이다.
fn open_label(
    key: Option<&[u8; 32]>,
    place: label::Place<'_>,
    sealed: Option<&[u8]>,
) -> Option<String> {
    label::open(key?, place, sealed?)
}

/// 「바뀜」 신호 — 기기 id 뿐이고 주인에게만 간다. 값·이름은 싣지 않는다. `switched` 는 올리기 스위치가 바뀐 것이다(기기가 붙은
/// 서버 프로세스가 기기에 알린다).
fn changed_event(operator_id: &str, owner: &str, switched: bool) -> Value {
    let mut e = json!({ "type": "usage.changed", "operatorId": operator_id, "audience": [owner] });
    if switched {
        e["uploadSwitched"] = json!(true);
    }
    e
}

/// 안내를 확인했다는 신호 — 그 사람의 다른 앱은 안내를 거두고, 기기가 붙은 서버 프로세스는 그 사람의 기기들에 알린다.
fn confirmed_event(owner: &str) -> Value {
    json!({ "type": "usage.changed", "noticeConfirmed": true, "audience": [owner] })
}

/// 그 사람의 폐기되지 않은 기기들.
async fn devices_of(pool: &PgPool, owner: &str) -> Vec<String> {
    sqlx::query_scalar(
        "select id::text from operator where owner_account_id = $1::uuid and revoked_at is null",
    )
    .bind(owner)
    .fetch_all(pool)
    .await
    .unwrap_or_else(|e| {
        eprintln!(
            "core: usage devices read failed ({})",
            crate::db_trace::kind(&e)
        );
        vec![]
    })
}

/// 기기에 지금 올려도 되는지 알린다 — 스위치가 켜져 있고 주인이 안내를 확인했을 때만 켬이다. 그 프레임을 안다고 밝힌 기기에만 간다.
async fn tell_device(pool: &PgPool, hub: &OperatorHub, operator_id: &str) {
    if hub.reports_usage(operator_id) != Some(true) {
        return;
    }
    let on: Result<Option<bool>, _> =
        sqlx::query_scalar(
            "select o.usage_upload and exists (select 1 from provider_usage_notice n where n.account_id = o.owner_account_id) \
               from operator o where o.id = $1::uuid",
        )
        .bind(operator_id)
        .fetch_optional(pool)
        .await;
    match on {
        Ok(Some(on)) => {
            hub.send_usage_upload(operator_id, on);
        }
        Ok(None) => {}
        Err(e) => eprintln!(
            "core: usage switch read failed ({})",
            crate::db_trace::kind(&e)
        ),
    }
}

/// 일꾼을 띄운다 — 권한이 없으면 이 기능만 끈다.
pub fn spawn(core: Arc<OperatorCore>) {
    let (mut frames, mut events) = (core.hub.subscribe_frames(), core.events.subscribe());
    tokio::spawn(async move {
        match crate::write::missing_in(&core.write, PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {}
            Ok(m) => {
                eprintln!("core: provider usage off (missing {})", m.join(", "));
                return;
            }
            Err(_) => {
                eprintln!("core: provider usage off (privilege check failed)");
                return;
            }
        }
        let teller = core.clone();
        tokio::spawn(async move {
            loop {
                let ids = tokio::select! {
                    f = frames.recv() => match f {
                        Ok((id, f)) if f.get("type").and_then(Value::as_str) == Some("hello") => vec![id],
                        Ok(_) => continue,
                        Err(broadcast::error::RecvError::Lagged(_)) => teller.hub.online_ids(),
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                    e = events.recv() => match e {
                        Ok(e) if e.get("uploadSwitched") == Some(&Value::Bool(true)) => {
                            e.get("operatorId").and_then(Value::as_str).map(str::to_owned).into_iter().collect()
                        }
                        Ok(e) if e.get("type").and_then(Value::as_str) == Some("usage.changed")
                            && e.get("noticeConfirmed") == Some(&Value::Bool(true)) =>
                        {
                            match e.pointer("/audience/0").and_then(Value::as_str) {
                                Some(owner) => devices_of(&teller.write, owner).await,
                                None => continue,
                            }
                        }
                        Ok(e) => {
                            refresh::heard(&teller, &e).await;
                            continue;
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => teller.hub.online_ids(),
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                };
                for id in ids {
                    tell_device(&teller.write, &teller.hub, &id).await;
                }
            }
        });
        let lane = core.hub.usage_lane();
        lane.open();
        let mut last: HashMap<String, Instant> = HashMap::new();
        loop {
            let notified = lane.0.1.notified();
            let now = Instant::now();
            match lane.take(&last, now) {
                Ok((id, frame)) => {
                    last.retain(|_, t| now.saturating_duration_since(*t) < MIN_GAP);
                    last.insert(id.clone(), now);
                    let at = now_ms();
                    let report = parse(&frame, at);
                    let ended = match &report {
                        None => refresh::Phase::Failed,
                        Some(r) => match store(&core.write, &id, r, core.usage_key.get(), at).await
                        {
                            Ok(_) if *r == Report::Off => refresh::Phase::Off,
                            Ok(_) => refresh::Phase::Done,
                            Err(e) => {
                                // 종류만 — DB 오류 글에는 줄 내용이 섞일 수 있다.
                                eprintln!(
                                    "core: provider usage write failed ({})",
                                    crate::db_trace::kind(&e)
                                );
                                refresh::Phase::Failed
                            }
                        },
                    };
                    // 적은 **뒤에** 끝났다고 알린다 — 화면이 다시 읽으면 새 값이 있다.
                    if let Some(n) = frame.get(refresh::ANSWER).and_then(Value::as_i64) {
                        refresh::answered(&core, &id, n, ended).await;
                    }
                }
                Err(None) => notified.await,
                Err(Some(wait)) => {
                    let _ = tokio::time::timeout(wait, notified).await;
                }
            }
        }
    });
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

// ---- 보기·끄기 ----

/// 사람이 로그인한 세션만. 익명은 401, 에이전트·기기 토큰은 403.
#[allow(clippy::result_large_err)] // 거절이 곧 axum 응답이다.
pub(super) fn person(auth: &Auth) -> Result<Account, Response> {
    if auth.account.is_none() && auth.operator.is_none() {
        return Err(json_err(
            StatusCode::UNAUTHORIZED,
            "unauthorized",
            "authentication required",
        ));
    }
    match &auth.account {
        Some(me) if super::decide_routes::human_session(me, auth) => Ok(me.clone()),
        _ => Err(json_err(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only a signed-in person can see or change their own AI usage",
        )),
    }
}

pub(super) fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// 내 기기 × 내 풀 × 계정. 관리자 예외가 없다. 끈 기기는 연결 이름과 계정 수만 남는다. 지우는 일이 늦어도 7일이 지난 값은 싣지 않는다.
pub const MINE_SQL: &str = concat!(
    "select o.id::text, o.name, o.label, ",
    ms_of!("o.last_seen_at"),
    ", o.usage_upload, c.id::text, c.pool_harness, c.pool_name, p.capacity, \
     u.account_ref, u.label_sealed, u.same_key, u.limits::text, u.failure, ",
    ms_of!("u.read_at"),
    ", ",
    ms_of!("u.reported_at"),
    " from operator o \
      left join (credential_presence p join exec_credential c \
                   on c.id = p.credential_id and c.kind = 'pool' and c.owner_account_id = $1::uuid) \
        on p.operator_id = o.id \
      left join provider_usage u \
        on u.credential_id = p.credential_id and u.operator_id = o.id and o.usage_upload \
       and coalesce(u.read_at, u.first_seen_at) > now() - interval '7 days' \
     where o.owner_account_id = $1::uuid and o.revoked_at is null \
     order by o.created_at, o.id, c.pool_harness, c.pool_name, u.account_ref"
);

/// [`MINE_SQL`] 의 한 줄(칸 순서 그대로).
type Mine = (
    String,
    String,
    Option<String>,
    Option<i64>,
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<String>,
    Option<Vec<u8>>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<i64>,
);

fn iso(ms: Option<i64>) -> Value {
    ms.map_or(Value::Null, |m| json!(iso_from_ms(m)))
}

/// 저장한 한도 → 응답 꼴(초기화 시각은 ISO).
fn limits_view(raw: Option<&str>) -> Value {
    let v: Value = raw
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or(Value::Null);
    let one = |w: &Value| {
        let mut o =
            json!({ "usedPercent": w["usedPercent"], "resetsAt": iso(w["resetsAtMs"].as_i64()) });
        if let Some(l) = w.get("label") {
            o["label"] = l.clone();
        }
        o
    };
    let opt = |k: &str| v.get(k).map_or(Value::Null, one);
    let models: Vec<Value> = v["modelWeekly"]
        .as_array()
        .into_iter()
        .flatten()
        .map(one)
        .collect();
    json!({ "session": opt("session"), "weekly": opt("weekly"), "modelWeekly": models })
}

/// `GET /accounts/me/provider-usage`
///
/// `enabled` 는 이 서버에서 기능이 켜졌는지다. 늘 싣는다 — 이 칸이 없는 응답은 칸을 모르는 옛 서버이고, 켜졌는지 알 수 없다.
pub async fn mine(State(core): State<Arc<OperatorCore>>, req: Request) -> Response {
    let auth = req.extensions().get::<Auth>().cloned().unwrap_or_default();
    let me = match person(&auth) {
        Ok(m) => m,
        Err(r) => return no_store(r),
    };
    let rows: Vec<Mine> = match sqlx::query_as(MINE_SQL)
        .bind(&me.id)
        .fetch_all(&core.pool)
        .await
    {
        Ok(r) => r,
        Err(e) => return no_store(internal(e)),
    };
    // 꺼진 서버에서는 안내를 띄우지 않는다 — 확인해도 시작되는 것이 없다.
    let enabled = core.hub.usage_lane().is_open();
    let needs_notice = enabled
        && match confirmed(&core.write, &me.id).await {
            Ok(done) => !done,
            Err(e) => return no_store(internal(e)),
        };
    // 비교용 값은 내보내지 않는다 — 이 응답 안에서만 뜻이 있는 번호로 바꾼다. 값 순서라 계정이 늘거나 줄지 않으면 번호가 그대로다.
    let keys: BTreeSet<&str> = rows.iter().filter_map(|r| r.11.as_deref()).collect();
    let group = |k: Option<&str>| {
        k.and_then(|k| keys.iter().position(|x| *x == k))
            .map(|i| i + 1)
    };
    let mut devices: Vec<Value> = vec![];
    for r in &rows {
        if devices.last().is_none_or(|d| d["operatorId"] != json!(r.0)) {
            devices.push(json!({
                "operatorId": r.0, "name": r.1, "label": r.2, "lastSeenAt": iso(r.3),
                "online": core.hub.is_online(&r.0), "upload": r.4,
                "canReport": core.hub.reports_usage(&r.0),
                // 끈 기기의 새로고침은 보이지 않는다 — 값도 없다.
                "refresh": if r.4 {
                    core.usage_refresh.view(&r.0, &me.id, core.hub.is_online(&r.0), now_ms())
                } else {
                    Value::Null
                },
                "pools": [],
            }));
        }
        let Some(pools) = devices.last_mut().and_then(|d| d["pools"].as_array_mut()) else {
            continue;
        };
        let Some(cred) = &r.5 else { continue };
        if pools
            .last()
            .is_none_or(|p| p["credentialId"] != json!(cred))
        {
            pools.push(json!({
                "credentialId": cred, "harness": r.6, "pool": r.7, "accountCount": r.8, "accounts": [],
            }));
        }
        if let (Some(account), Some(list)) = (
            &r.9,
            pools.last_mut().and_then(|p| p["accounts"].as_array_mut()),
        ) {
            let place = label::Place::new(cred, &r.0, account);
            let name = open_label(core.usage_key.get(), place, r.10.as_deref());
            list.push(json!({
                "account": account, "label": name, "sameGroup": group(r.11.as_deref()),
                "limits": limits_view(r.12.as_deref()), "failure": r.13,
                "readAt": iso(r.14), "reportedAt": iso(r.15),
            }));
        }
    }
    no_store(super::operator_rest::json_text(
        json!({
            "devices": devices, "enabled": enabled, "needsNotice": needs_notice, "now": iso_from_ms(now_ms()),
        })
        .to_string(),
    ))
}

async fn confirmed(pool: &PgPool, me: &str) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "select exists (select 1 from provider_usage_notice where account_id = $1::uuid)",
    )
    .bind(me)
    .fetch_one(pool)
    .await
}

/// `PUT /accounts/me/provider-usage/notice` `{ confirmed: true }` — 올리기 전 안내를 확인했다. 본인의 로그인 세션만.
///
/// 사람마다 이 서버에서 한 번이다. 다시 불러도 처음 시각이 남고 알림도 다시 가지 않는다. 거두는 길은 없다 — 멈추는 것은 기기마다의
/// 스위치다. 기능이 꺼진 서버는 409 다(안내를 띄우지 않았으니 받을 확인도 없다).
pub async fn confirm_notice(State(core): State<Arc<OperatorCore>>, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let body = match read_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return no_store(r),
    };
    let auth = parts.extensions.get::<Auth>().cloned().unwrap_or_default();
    let me = match person(&auth) {
        Ok(m) => m,
        Err(r) => return no_store(r),
    };
    let yes = matches!(&body, Body::Json(Value::Object(o)) if o.get("confirmed") == Some(&Value::Bool(true)));
    if !yes {
        return no_store(json_err(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "confirmed",
        ));
    }
    if !core.hub.usage_lane().is_open() {
        return no_store(json_err(
            StatusCode::CONFLICT,
            "usage_off",
            "AI usage is not turned on for this server",
        ));
    }
    let first = match confirm(&core.write, &me.id).await {
        Ok(f) => f,
        Err(e) => return no_store(internal(e)),
    };
    if first {
        for id in devices_of(&core.write, &me.id).await {
            tell_device(&core.write, &core.hub, &id).await;
        }
        record_audit(
            &core.write,
            AuditEntry {
                action: "account.usage_notice",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(&me.id),
                ip: ip_of(&parts, &core.trust).as_deref(),
                detail: json!({ "confirmed": true }),
            },
        )
        .await;
    }
    no_store(
        super::operator_rest::json_text(json!({ "needsNotice": false }).to_string())
            .into_response(),
    )
}

/// 확인을 적는다. 처음이면 같은 트랜잭션에서 「바뀜」을 알리고 참이다.
async fn confirm(pool: &PgPool, me: &str) -> Result<bool, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let first = sqlx::query(
        "insert into provider_usage_notice (account_id) values ($1::uuid) on conflict do nothing",
    )
    .bind(me)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if first {
        emit_event(&mut tx, &confirmed_event(me)).await?;
    }
    tx.commit().await?;
    Ok(first)
}

/// `PUT /operators/{id}/usage-upload` `{ enabled }` — 기기 주인만. 남의 기기는 없는 것과 같은 404 다.
/// 끄면 같은 트랜잭션에서 그 기기의 값이 모두 지워진다(migration 340 의 트리거).
pub async fn set_upload(
    State(core): State<Arc<OperatorCore>>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let (parts, body) = req.into_parts();
    let body = match read_body(&parts.headers, body).await {
        Ok(b) => b,
        Err(r) => return r,
    };
    let auth = parts.extensions.get::<Auth>().cloned().unwrap_or_default();
    let me = match person(&auth) {
        Ok(m) => m,
        Err(r) => return r,
    };
    let enabled = match &body {
        Body::Json(Value::Object(o)) => o.get("enabled").and_then(Value::as_bool),
        _ => None,
    };
    let Some(enabled) = enabled else {
        return json_err(StatusCode::BAD_REQUEST, "bad_request", "enabled");
    };
    let not_found = || json_err(StatusCode::NOT_FOUND, "not_found", "no such device");
    if !is_zod_uuid(&id) {
        return not_found();
    }
    let changed = match switch(&core.write, &me.id, &id, enabled).await {
        Ok(Some(c)) => c,
        Ok(None) => return not_found(),
        Err(e) => return internal(e),
    };
    if changed {
        tell_device(&core.write, &core.hub, &id).await;
        record_audit(
            &core.write,
            AuditEntry {
                action: "operator.usage_upload",
                actor_id: Some(&me.id),
                actor_handle: Some(&me.handle),
                target: Some(&id),
                ip: ip_of(&parts, &core.trust).as_deref(),
                detail: json!({ "enabled": enabled }),
            },
        )
        .await;
    }
    no_store(
        super::operator_rest::json_text(json!({ "operatorId": id, "upload": enabled }).to_string())
            .into_response(),
    )
}

/// 스위치를 바꾼다. 내 기기가 아니면 None, 바뀐 것이 없으면 `Some(false)`.
async fn switch(
    pool: &PgPool,
    me: &str,
    id: &str,
    enabled: bool,
) -> Result<Option<bool>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let before: Option<bool> = sqlx::query_scalar(
        "select usage_upload from operator \
          where id = $1::uuid and owner_account_id = $2::uuid and revoked_at is null for update",
    )
    .bind(id)
    .bind(me)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(before) = before else {
        return Ok(None);
    };
    if before == enabled {
        return Ok(Some(false));
    }
    sqlx::query("update operator set usage_upload = $2 where id = $1::uuid")
        .bind(id)
        .bind(enabled)
        .execute(&mut *tx)
        .await?;
    emit_event(&mut tx, &changed_event(id, me, true)).await?;
    tx.commit().await?;
    Ok(Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;
    const DAY: i64 = 24 * 60 * 60 * 1000;

    fn frame(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }
    fn pools(v: Value) -> Vec<PoolReport> {
        match parse(&frame(v), NOW) {
            Some(Report::Pools(p)) => p,
            o => panic!("{o:?}"),
        }
    }
    fn one(a: Value) -> AccountReport {
        pools(json!({"pools": [{"harness": "claude-code", "pool": "team", "accounts": [a]}]}))[0]
            .accounts[0]
            .clone()
    }

    #[test]
    fn only_known_fields_survive() {
        let a = one(json!({
            "account": "a1", "label": " Team\u{202E}\u{0007} One ", "token": "secret", "ownerId": "x",
            "readAtMs": NOW + DAY, "error": "boom at /some/path",
            "session": {"usedPercent": 250, "resetsAtMs": null, "raw": "x"},
            "weekly": {"usedPercent": -3, "resetsAtMs": NOW + 900 * DAY},
            "modelWeekly": (0..20).map(|i| json!({"label": format!("m{i}"), "window": {"usedPercent": 12.34, "resetsAtMs": NOW}})).collect::<Vec<_>>(),
        }));
        assert_eq!(a.label.as_deref(), Some("Team One"));
        assert_eq!(a.failure, Some("other"));
        assert_eq!(a.read_at_ms, Some(NOW), "앞날은 서버 시각으로");
        assert_eq!(
            a.limits["session"],
            json!({"usedPercent": 100.0, "resetsAtMs": null})
        );
        assert_eq!(
            a.limits["weekly"],
            json!({"usedPercent": 0.0, "resetsAtMs": null})
        );
        assert_eq!(
            a.limits["modelWeekly"].as_array().unwrap().len(),
            MAX_MODELS
        );
        assert_eq!(a.limits["modelWeekly"][0]["usedPercent"], json!(12.3));
        assert!(!format!("{a:?}").contains("secret"));
        assert_eq!(
            clean_text(&"가".repeat(500), 120).unwrap().chars().count(),
            120
        );
    }

    #[test]
    fn caps_and_misshapen_pieces_do_not_count_as_complete() {
        let many: Vec<Value> = (0..40)
            .map(|i| json!({"account": format!("a{i}")}))
            .collect();
        let p = pools(json!({"pools": [
            {"harness": "claude-code", "pool": "team", "complete": true, "accounts": many},
            {"harness": "claude-code", "pool": "team", "complete": true, "accounts": []},
            {"harness": "codex", "pool": "bad", "complete": true, "accounts": [{"account": "../x"}]},
            {"harness": "codex", "pool": "ok", "complete": true, "accounts": []},
            {"harness": "nope", "pool": "ok", "accounts": []},
        ]}));
        assert_eq!(p.len(), 3, "같은 풀은 처음 것만, 모르는 하네스는 버린다");
        assert_eq!(p[0].accounts.len(), MAX_ACCOUNTS);
        assert!(!p[0].complete && !p[1].complete && p[2].complete);
        let lots: Vec<Value> = (0..30)
            .map(|i| json!({"harness": "codex", "pool": format!("p{i}"), "accounts": []}))
            .collect();
        assert_eq!(pools(json!({ "pools": lots })).len(), MAX_POOLS);
        assert_eq!(
            parse(&frame(json!({"enabled": false})), NOW),
            Some(Report::Off)
        );
        assert_eq!(parse(&frame(json!({})), NOW), None);
    }

    #[test]
    fn size_is_checked_before_the_tree_is_built() {
        let pad = "x".repeat(MAX_FRAME_BYTES);
        assert!(oversized(&format!(
            r#"{{"pad":"{pad}","type":"usage.report"}}"#
        )));
        assert!(!oversized(r#"{"type":"usage.report"}"#));
        assert!(!oversized(&format!(
            r#"{{"type":"pty.output","bytes":"{pad} usage.report"}}"#
        )));
    }

    #[test]
    fn same_key_is_bound_to_owner_harness_and_server() {
        let (k1, k2) = ([1u8; 32], [2u8; 32]);
        let v = "0123456789abcdef";
        let base = same_key(Some(&k1), "o1", "codex", v).unwrap();
        assert_eq!(base.len(), 64);
        assert!(!base.contains(v));
        for other in [
            same_key(Some(&k2), "o1", "codex", v),
            same_key(Some(&k1), "o2", "codex", v),
            same_key(Some(&k1), "o1", "claude-code", v),
        ] {
            assert_ne!(other.as_ref(), Some(&base));
        }
        assert_eq!(same_key(None, "o1", "codex", v), None);
    }

    #[test]
    fn seven_days_run_from_the_reading() {
        let read = |at: i64| {
            one(
                json!({"account": "a", "label": "L", "readAtMs": at, "session": {"usedPercent": 5}}),
            )
        };
        let r = next_row(None, &read(NOW - DAY), None, NOW).unwrap();
        assert_eq!(r.read_at_ms, Some(NOW - DAY));
        // 같은 옛 값을 계속 올려도 읽은 때부터 7일이면 두지 않는다.
        assert_eq!(
            next_row(Some(&r), &read(NOW - DAY), None, NOW + 6 * DAY),
            None
        );
        // 한 번도 못 읽은 계정: 처음 받은 때를 잇고, 7일이 지나면 이름을 비운다. 계속 올려도 다시 시작하지 않는다.
        let never = one(json!({"account": "a", "label": "L", "error": "timeout"}));
        let first = next_row(None, &never, None, NOW).unwrap();
        let later = next_row(Some(&first), &never, None, NOW + 6 * DAY).unwrap();
        assert_eq!(
            (later.first_seen_ms, later.label.as_deref()),
            (NOW, Some("L"))
        );
        let gone = next_row(Some(&later), &never, None, NOW + 8 * DAY).unwrap();
        assert_eq!(
            (gone.first_seen_ms, gone.label, gone.failure),
            (NOW, None, None)
        );
    }

    #[test]
    fn another_sign_in_does_not_inherit_the_old_numbers() {
        let read =
            |at: i64| one(json!({"account": "a", "readAtMs": at, "session": {"usedPercent": 90}}));
        let (a, b) = (Some("aa".to_owned()), Some("bb".to_owned()));
        let old = next_row(None, &read(NOW - 1000), a, NOW).unwrap();
        // 새 로그인인데 첫 재기가 실패해 옛 값이 딸려 왔다 — 되풀이해도 받지 않는다.
        let sw = next_row(Some(&old), &read(NOW - 1000), b.clone(), NOW).unwrap();
        assert_eq!((sw.read_at_ms, &sw.limits), (None, &json!({})));
        let again = next_row(Some(&sw), &read(NOW - 1000), b.clone(), NOW + 60_000).unwrap();
        assert_eq!(again.read_at_ms, None);
        let fresh = next_row(Some(&again), &read(NOW - 500), b, NOW + 60_000).unwrap();
        assert_eq!(fresh.read_at_ms, Some(NOW - 500));
    }

    #[test]
    fn a_missing_key_between_two_sign_ins_does_not_hide_the_switch() {
        let read =
            |at: i64| one(json!({"account": "a", "readAtMs": at, "session": {"usedPercent": 90}}));
        let (a, b) = (Some("aa".to_owned()), Some("bb".to_owned()));
        let first = next_row(None, &read(NOW - 1000), a.clone(), NOW).unwrap();
        let blank = next_row(Some(&first), &read(NOW - 1000), None, NOW).unwrap();
        assert_eq!(blank.same_key, a, "앞의 값을 남긴다");
        assert_eq!(blank.read_at_ms, Some(NOW - 1000));
        let sw = next_row(Some(&blank), &read(NOW - 1000), b.clone(), NOW).unwrap();
        assert_eq!(
            (sw.read_at_ms, &sw.limits, &sw.same_key),
            (None, &json!({}), &b)
        );
        let fresh = next_row(Some(&sw), &read(NOW - 500), b, NOW).unwrap();
        assert_eq!(fresh.read_at_ms, Some(NOW - 500));
        // 처음부터 비어 있으면 빈 채로 둔다.
        assert_eq!(
            next_row(None, &read(NOW), None, NOW).unwrap().same_key,
            None
        );
    }

    #[test]
    fn the_lane_keeps_the_last_report_and_spaces_them_out() {
        let lane = Lane::default();
        lane.put("a", frame(json!({"n": 0})));
        let (mut last, t) = (HashMap::new(), Instant::now());
        assert_eq!(lane.take(&last, t), Err(None), "열기 전에는 쌓지 않는다");
        lane.open();
        lane.put("a", frame(json!({"n": 1})));
        lane.put("a", frame(json!({"n": 2})));
        assert_eq!(lane.take(&last, t).unwrap().1["n"], 2);
        last.insert("a".to_owned(), t);
        lane.put("a", frame(json!({"n": 3})));
        assert_eq!(lane.take(&last, t), Err(Some(MIN_GAP)));
        lane.put("b", frame(json!({"n": 4})));
        assert_eq!(
            lane.take(&last, t).unwrap().0,
            "b",
            "기다리는 기기가 다른 기기를 막지 않는다"
        );
        assert_eq!(lane.take(&last, t + MIN_GAP).unwrap().1["n"], 3);
    }

    #[test]
    fn the_signal_carries_no_values() {
        assert_eq!(
            changed_event("op", "me", false),
            json!({"type": "usage.changed", "operatorId": "op", "audience": ["me"]})
        );
    }
}
