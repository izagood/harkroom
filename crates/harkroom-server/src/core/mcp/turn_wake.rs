//! S5.4 A3 — MCP `turn.wake`. TS `mcpPlugin.ts` 의 같은 도구와 `services/agentWakes.ts::scheduleWake` 를 옮긴다:
//! 채널 가시성 → 보고처(가시성·머리, 앵커와 같으면 버림) → 감시면 열린 감시의 보고처 물려받기 → 위임 확인 → 연속 상한(20) →
//! 감시면 사슬 시작 지시(`watchOriginFor`) → 대기 줄 게시(`kind: 'wake'`) → 예약 행·감시 대체·닫힌 시각 → 신호.
//!
//! - **두 커밋**(TS 와 같다): 대기 줄은 [`msg_post::post_in_tx`] 가 자기 tx 로 커밋하고(`message.created` 도 그 outbox), 예약 행은 다음
//!   tx 다. 그 사이에 죽으면 「시계 없는 대기 줄」이 남는 창도 TS 와 같다(TS 주석: 예약 발송 sweep 과 같은 순서로 감수).
//!   다른 점: TS 는 `message.created` 를 예약 커밋 **뒤**에 내고, Rust 는 게시 커밋에서 낸다 — 화면에는 같은 줄이 조금 일찍 선다.
//! - **TS 로 넘기는 것**(`None` — 아무것도 쓰지 않았다): zod 가 받지 않을 인자 · 게시 전 DB 오류 · `post_in_tx` 가 TS 몫이라고 한 글.
//! - 게시가 **커밋된 뒤**의 오류는 TS 로 넘기지 않는다(넘기면 대기 줄이 두 번 선다) — `internal` 로 답한다. TS 는 같은 자리에서 던진다.
use super::msg_post::{FoldRow, closed_watch_view, fold_sql};
use super::tools::err;
use crate::auth::Account;
use crate::core::audience::audience_for;
use crate::core::cause_link;
use crate::core::device_pick::Move;
use crate::core::msg_post::{self, Origin, Outcome, PostBody, PostState, iso_ms, now_ms};
use crate::core::msg_read::{channel_visible, is_uuid};
use crate::core::{turn_settle, wake_preempt};
use serde_json::{Map, Value, json};

/// 쓰기 풀에 이 권한이 다 있을 때만 Rust 가 답한다(`message.post` 권한에 더해) — 없으면 게시 **전에** TS 로 넘긴다.
/// 대기 줄만 서고 예약이 `internal` 로 실패하는 일을 막는다. 운영 GRANT: `grant select, insert on agent_wake` ·
/// `grant update (canceled_at) on agent_wake`.
pub const TURN_WAKE_PRIVILEGES: &[(&str, &str)] = &[
    ("agent_wake", "SELECT"),
    ("agent_wake", "INSERT"),
    ("agent_wake.canceled_at", "UPDATE"),
];

/// TS `WAKE_MIN_SEC`·`WAKE_MAX_SEC`. 사람의 새 발화 없이 이어진 예약 수에는 상한이 없다.
const WAKE_MIN_SEC: i64 = 60;
const WAKE_MAX_SEC: i64 = 6 * 60 * 60;
/// zod `reason.max(200)`(UTF-16).
const REASON_MAX: usize = 200;

/// TS `BAD_THREAD_MESSAGE`.
const BAD_THREAD: &str = "threadRootId must be a top-level message in this channel";

/// 골든 문장(TS `agentWakes.ts` 의 `WAKE_*`·`WATCH_ORIGIN_*` — `test/rustSqlFragments.test.ts` 가 대조한다).
struct Sql {
    report_head: String,
    delegation_held: String,
    open_watch_report_to: String,
    origin_cause: String,
    origin_ok: String,
    insert: String,
    /// `insert` + `auth_work_id`(280, `$5`) — 이 턴의 일을 정확히 알 때만 쓴다.
    insert_linked: String,
    replace_watch: String,
}

fn sql() -> &'static Sql {
    static S: std::sync::OnceLock<Sql> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let v: Value = serde_json::from_str(include_str!("../../../golden/sql_fragments.json"))
            .expect("golden/sql_fragments.json");
        let frag = |k: &str| {
            v[k].as_str()
                .unwrap_or_else(|| panic!("golden fragment {k}"))
                .to_string()
        };
        Sql {
            report_head: frag("wake_report_head"),
            delegation_held: frag("wake_delegation_held"),
            open_watch_report_to: frag("wake_open_watch_report_to"),
            origin_cause: frag("watch_origin_cause"),
            origin_ok: frag("watch_origin_ok"),
            insert: frag("wake_insert"),
            insert_linked: insert_with_work(&frag("wake_insert"), 5),
            replace_watch: frag("wake_replace_watch"),
        }
    })
}

/// P2a D1 — 작업 범위 변형(열쇠가 `''` 이 아닐 때만 쓴다. `''` 이면 위 골든 문장 그대로).
/// - 보고처 물려받기·감시 대체: 같은 작업과 작업 없는(`''`, 옛·스레드) 감시만 본다 — 다른 작업의 감시는 두고 간다.
/// - 넣기: `work_key` 칸을 더한다(표 단위 INSERT 가 덮는다).
struct WorkSql {
    open_watch_report_to: String,
    insert: String,
    /// `insert` + `auth_work_id`(280, `$6`).
    insert_linked: String,
    replace_watch: String,
}

fn splice(base: &str, at: &str, add: &str) -> String {
    let i = base
        .find(at)
        .unwrap_or_else(|| panic!("golden anchor {at}"));
    format!("{}{add}{}", &base[..i], &base[i..])
}

fn work_sql() -> &'static WorkSql {
    static S: std::sync::OnceLock<WorkSql> = std::sync::OnceLock::new();
    S.get_or_init(|| {
        let g = sql();
        let insert = g
            .insert
            .replacen("wake_at, mandate_id)", "wake_at, mandate_id, work_key)", 1)
            .replacen("where id = $3::uuid))", "where id = $3::uuid), $5)", 1);
        assert!(insert.contains("work_key)") && insert.contains("), $5)"));
        WorkSql {
            open_watch_report_to: splice(
                &g.open_watch_report_to,
                " order by m.seq desc",
                " and w.work_key in ('', $3)",
            ),
            insert_linked: insert_with_work(&insert, 6),
            insert,
            replace_watch: splice(
                &g.replace_watch,
                "\n      returning",
                " and w.work_key in ('', $5)",
            ),
        }
    })
}

/// 예약 넣기 문장에 `auth_work_id` 칸(마이그레이션 280)을 더한다 — `n` 은 그 값의 자리 번호다.
fn insert_with_work(base: &str, n: usize) -> String {
    let out = base.replacen(
        "wake_at, mandate_id",
        "wake_at, auth_work_id, mandate_id",
        1,
    );
    let out = out.replacen(
        "$4::timestamptz, (select",
        &format!("$4::timestamptz, ${n}::uuid, (select"),
        1,
    );
    assert!(
        out.contains("wake_at, auth_work_id, ") && out.contains(&format!("${n}::uuid, (select"))
    );
    out
}

/// 예약 넣기 문장 — `scoped` 는 작업 열쇠(`work_key`), `linked` 는 이 턴의 일(`auth_work_id`)을 같이 적나. 시험이 같은 문장을 쓴다.
pub fn reserve_sql(scoped: bool, linked: bool) -> &'static str {
    match (scoped, linked) {
        (false, false) => &sql().insert,
        (false, true) => &sql().insert_linked,
        (true, false) => &work_sql().insert,
        (true, true) => &work_sql().insert_linked,
    }
}

/// zod 가 받는 인자. 모르는 키는 zod 처럼 버린다.
#[derive(Debug, PartialEq, Eq)]
struct Args {
    channel: String,
    thread: String,
    not_before_sec: i64,
    reason: String,
    report_to: Option<(String, String)>,
    watch: bool,
    delegation: Option<String>,
}

fn uuid_of(o: &Map<String, Value>, key: &str) -> Option<String> {
    o.get(key)?
        .as_str()
        .filter(|s| is_uuid(s))
        .map(str::to_owned)
}

/// 기기를 옮기는 예약의 사유 앞에 붙는 말 — 이 턴의 일을 몰라 다음 턴에 잇지 못할 때. 짐작해서 채우지 않는다.
/// 대기 줄은 한 줄로 잘려 보이므로 앞에 둔다.
const NOT_LINKED: &str = "맡은 일을 다음 턴에 잇지 못했다 — 권한을 다시 물을 수 있다";

/// `devices` 가 온 예약의 판정. `Ok(None)` 은 `devices` 가 없거나 꺼져 있는 것(지금 동작).
async fn moving(
    st: &PostState,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
) -> Result<Result<Option<Move>, String>, sqlx::Error> {
    use crate::core::device_pick::{self as dp, Mode, Refusal};
    if dp::mode(&me.id) != Some(Mode::On) {
        return Ok(Ok(None));
    }
    let list = match dp::parse_list(args) {
        Ok(None) => return Ok(Ok(None)),
        Ok(Some(l)) => l,
        Err(m) => return Ok(Err(err("bad_request", m))),
    };
    let no = |r: Refusal| Ok(Err(err(r.code(), r.message())));
    let Some(owner) = dp::owner_asked(&st.write, &me.id, cause, &me.id).await? else {
        return no(Refusal::NotOwner);
    };
    // 꼴이 틀린 인자는 아래 `parse_from` 과 같은 답(`None`)이 되게 여기서는 판정하지 않는다.
    let Some(thread) = args.as_object().and_then(|o| uuid_of(o, "threadRootId")) else {
        return Ok(Ok(None));
    };
    let devices = match dp::check(&st.write, &me.id, Some(&thread), &list).await? {
        Ok(d) => d,
        Err(r) => return no(r),
    };
    let mut c = st.write.acquire().await?;
    let lease = match cause.filter(|c| is_uuid(c)) {
        Some(cause) => dp::running_lease(&mut c, &me.id, cause).await?,
        None => None,
    };
    Ok(match lease {
        Some(lease) => Ok(Some(Move {
            agent: me.id.clone(),
            thread,
            devices,
            owner,
            lease,
        })),
        None => Err(err(
            "no_running_turn",
            "the running turn is not known, so the next turn cannot wait for it to end",
        )),
    })
}

/// zod `inputSchema` 를 그대로 받는 인자만 `Some`(틀린 꼴 → TS 가 검증 오류를 낸다).
fn parse(args: &Value) -> Option<Args> {
    parse_from(args, WAKE_MIN_SEC)
}

/// [`parse`] — `min` 은 `notBeforeSec` 의 하한이다. 기기를 옮기는 예약은 지금 턴이 끝나기를 기다리므로 하한이 없다.
fn parse_from(args: &Value, min: i64) -> Option<Args> {
    let Value::Object(o) = args else { return None };
    let channel = uuid_of(o, "channelId")?;
    let thread = uuid_of(o, "threadRootId")?;
    // zod `number().int()` — JS 수라 `60.0` 도 정수다.
    let n = o.get("notBeforeSec")?.as_f64()?;
    if n.fract() != 0.0 || n < min as f64 || n > WAKE_MAX_SEC as f64 {
        return None;
    }
    let reason = o.get("reason")?.as_str()?;
    let len = reason.encode_utf16().count();
    if len == 0 || len > REASON_MAX {
        return None;
    }
    let report_to = match o.get("reportTo") {
        None => None,
        Some(Value::Object(r)) => Some((uuid_of(r, "channelId")?, uuid_of(r, "threadRootId")?)),
        _ => return None,
    };
    let watch = match o.get("watch") {
        None => false,
        Some(Value::Bool(b)) => *b,
        _ => return None,
    };
    let delegation = match o.get("delegationId") {
        None => None,
        Some(_) => Some(uuid_of(o, "delegationId")?.to_lowercase()),
    };
    Some(Args {
        channel,
        thread,
        not_before_sec: n as i64,
        reason: reason.to_owned(),
        report_to,
        watch,
        delegation,
    })
}

/// TS `wake` meta — 키 순서는 jsonb 가 정하므로 뜻만 같다.
fn wake_meta(
    wake_at: &str,
    reason: &str,
    report: Option<&(String, String)>,
    watch: bool,
    origin: Option<&str>,
    delegation: Option<&str>,
) -> Map<String, Value> {
    let mut w = Map::new();
    w.insert("wakeAt".into(), Value::from(wake_at));
    w.insert("reason".into(), Value::from(reason));
    if let Some((c, t)) = report {
        w.insert(
            "reportTo".into(),
            json!({ "channelId": c, "threadRootId": t }),
        );
    }
    if watch {
        w.insert("watch".into(), Value::Bool(true));
    }
    if let Some(o) = origin {
        w.insert("origin".into(), Value::from(o));
    }
    if let Some(d) = delegation {
        w.insert("delegationId".into(), Value::from(d));
    }
    let mut meta = Map::new();
    meta.insert("kind".into(), Value::from("wake"));
    meta.insert("wake".into(), Value::Object(w));
    meta
}

/// TS `ORIGIN_ID_RE` — 대소문자 무관 uuid.
fn origin_id_ok(s: &str) -> bool {
    is_uuid(&s.to_ascii_lowercase())
}

/// TS `watchOriginFor`.
async fn watch_origin(
    st: &PostState,
    me: &str,
    channel: &str,
    thread: &str,
    chain_cause: Option<&str>,
) -> Result<Option<String>, sqlx::Error> {
    let Some(c) = chain_cause else {
        return Ok(None);
    };
    let mut conn = st.read.acquire().await?;
    let Some(cause) = cause_link::verified_cause_link(&mut conn, me, c, now_ms(), iso_ms).await?
    else {
        return Ok(None);
    };
    let row: Option<(String, Option<bool>, Option<String>)> =
        sqlx::query_as(sql().origin_cause.as_str())
            .bind(&cause)
            .fetch_optional(&mut *conn)
            .await?;
    let Some((kind, watch, origin)) = row else {
        return Ok(None);
    };
    let inherited = origin.filter(|o| kind == "wake" && watch == Some(true) && origin_id_ok(o));
    let candidate = inherited.unwrap_or(cause);
    let ok = sqlx::query(sql().origin_ok.as_str())
        .bind(&candidate)
        .bind(channel)
        .bind(thread)
        .fetch_optional(&mut *conn)
        .await?
        .is_some();
    Ok(ok.then_some(candidate))
}

/// 게시 전 판정 — `Ok(Err(답))` 은 거절 글자, `Err` 는 DB 오류(→ TS).
async fn pre_checks(
    st: &PostState,
    me: &str,
    a: &Args,
    key: &str,
) -> Result<Result<Option<(String, String)>, String>, sqlx::Error> {
    if !channel_visible(&st.read, me, &a.channel).await? {
        return Ok(Err(err("forbidden", "not a member of this channel")));
    }
    // 보고처는 내가 쓸 수 있는 스레드 머리여야 한다. 앵커와 같으면 싣지 않는다(TS 는 글자 그대로 견준다).
    let mut report = None;
    if let Some((rc, rt)) = a.report_to.as_ref().filter(|(_, t)| *t != a.thread) {
        if !channel_visible(&st.read, me, rc).await? {
            return Ok(Err(err(
                "forbidden",
                "reportTo: not a member of that channel",
            )));
        }
        let head = sqlx::query(sql().report_head.as_str())
            .bind(rt)
            .bind(rc)
            .fetch_optional(&st.read)
            .await?
            .is_some();
        if !head {
            return Ok(Err(err(
                "bad_report_to",
                "reportTo.threadRootId 는 그 채널의 최상위 글(스레드 머리) id 여야 한다",
            )));
        }
        report = Some((rc.clone(), rt.clone()));
    }
    // TS `scheduleWake` — 대체될 감시의 보고처를 물려받는다(새 예약이 말하지 않았다고 다른 스레드의 약속이 사라지지 않게).
    if report.is_none() && a.watch {
        let v: Option<Option<Value>> = if key.is_empty() {
            sqlx::query_scalar(sql().open_watch_report_to.as_str())
                .bind(&a.thread)
                .bind(me)
                .fetch_optional(&st.read)
                .await?
        } else {
            sqlx::query_scalar(work_sql().open_watch_report_to.as_str())
                .bind(&a.thread)
                .bind(me)
                .bind(key)
                .fetch_optional(&st.read)
                .await?
        };
        report = v.flatten().as_ref().and_then(turn_settle::report_to);
    }
    if let Some(d) = a.delegation.as_deref() {
        let held = sqlx::query(sql().delegation_held.as_str())
            .bind(d)
            .bind(me)
            .fetch_optional(&st.read)
            .await?
            .is_some();
        if !held {
            return Ok(Err(err(
                "bad_delegation",
                "내가 넘겼고 아직 결말이 안 난 위임만 적을 수 있다 — 결말이 났으면 예약이 필요 없다",
            )));
        }
    }
    Ok(Ok(report))
}

/// 게시 뒤 tx — 예약 행 → 감시 대체·닫힌 시각 → 신호(outbox). 돌려주는 것은 (예약 id, `replaced` 조각들).
#[allow(clippy::too_many_arguments)]
async fn schedule_tx(
    st: &PostState,
    me: &str,
    a: &Args,
    key: &str,
    report: Option<&(String, String)>,
    message_id: &str,
    wake_at: &str,
    cause: Option<&str>,
    moving: bool,
) -> Result<(String, Vec<String>), sqlx::Error> {
    let mut tx = st.write.begin().await?;
    let target = report
        .map(|(_, t)| t.as_str())
        .unwrap_or(&a.thread)
        .to_lowercase();
    if a.watch {
        // 앵커와 보고처 둘 다로 줄 세운다 — 정렬해서 잡아 서로 기다리지 않게(TS 와 같은 키).
        let mut keys = vec![a.thread.to_lowercase(), target.clone()];
        keys.sort();
        keys.dedup();
        for t in keys {
            sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
                .bind(format!("agent_wake:watch:{me}:{t}"))
                .execute(&mut *tx)
                .await?;
        }
    }
    // 이 턴의 일(280, 적기만) — 예약이 울릴 때 깨움 행이 잇는다. 정확히 모르거나 담당이 아니면 칸을 적지 않는다.
    let work = crate::core::wake_origin::handed_work(&mut tx, me, cause).await;
    let mut q = sqlx::query_scalar(reserve_sql(!key.is_empty(), work.is_some()))
        .bind(me)
        .bind(&a.channel)
        .bind(message_id)
        .bind(wake_at);
    if !key.is_empty() {
        q = q.bind(key);
    }
    if let Some(w) = work.as_deref() {
        q = q.bind(w);
    }
    let id: String = q.fetch_one(&mut *tx).await?;
    if moving {
        // 다음 턴도 이 턴을 시킨 사람의 턴이다 — 대기 줄에 옮겨 적는다.
        crate::core::principal_shadow::stamp_wait_line(&mut tx, message_id, me, cause).await;
    }
    let mut signal = wake_preempt::Preempted::default();
    let mut replaced = Vec::new();
    if a.watch {
        let replace = if key.is_empty() {
            sql().replace_watch.as_str()
        } else {
            work_sql().replace_watch.as_str()
        };
        let mut q = sqlx::query_as(replace)
            .bind(&a.thread)
            .bind(me)
            .bind(&target)
            .bind(&id);
        if !key.is_empty() {
            q = q.bind(key);
        }
        let rows: Vec<FoldRow> = q.fetch_all(&mut *tx).await?;
        if !rows.is_empty() {
            let ids: Vec<String> = rows.iter().map(|r| r.2.clone()).collect();
            let at = turn_settle::now_iso(&mut tx).await?;
            sqlx::query(fold_sql().1.as_str())
                .bind(&ids)
                .bind(at)
                .bind("canceledAt")
                .execute(&mut *tx)
                .await?;
        }
        for (wid, w_at, mid, body, deleted, report_to, root) in rows {
            let r = report_to.as_ref().and_then(turn_settle::report_to);
            replaced.push(closed_watch_view(
                &wid,
                &w_at,
                &mid,
                body.as_deref(),
                deleted,
                r.as_ref(),
                &root,
            ));
            if let Some(r) = r {
                signal.report.push(r);
            }
            signal.rows.push(mid);
        }
    }
    // TS `announceReportWakes([report, ...replaced 보고처])` — 새 예약의 보고처가 먼저다.
    if let Some(r) = report {
        signal.report.insert(0, r.clone());
    }
    wake_preempt::announce(&mut tx, &signal).await?;
    tx.commit().await?;
    Ok((id, replaced))
}

/// 답 글자. `None` 이면 TS 로 넘긴다(아무것도 쓰지 않았다).
pub async fn answer(
    st: &PostState,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
    turn: Option<&str>,
    operator: bool,
) -> Option<String> {
    let moving = match moving(st, me, args, cause.filter(|_| operator))
        .await
        .ok()?
    {
        Ok(m) => m,
        Err(refused) => return Some(refused),
    };
    let mut a = match &moving {
        Some(_) => parse_from(args, 0)?,
        None => parse(args)?,
    };
    // 옮기는 예약은 턴이 끝나면 바로 울린다. 하한(60초)까지의 값은 「바로」다.
    if moving.is_some() && a.not_before_sec <= WAKE_MIN_SEC {
        a.not_before_sec = 0;
    }
    // P2a D1 — 이 턴의 작업(쪼개기 `on`·오퍼레이터를 거친 원인 글일 때만, 아니면 `''` = 옛 동작). 내 열린 작업만 고른다.
    let key = crate::core::work_scope::turn_work(
        &st.read,
        &me.id,
        &a.channel,
        &a.thread,
        cause.filter(|_| operator),
    )
    .await
    .ok()?;
    let report = match pre_checks(st, &me.id, &a, &key).await.ok()? {
        Ok(r) => r,
        Err(refused) => return Some(refused),
    };
    // TS `chainCause`·`storedTurnId` — 오퍼레이터를 거친 요청의 헤더만. 깊이 원인(`causeMessageId`)은 싣지 않는다(TS 와 같다).
    let chain_cause = cause.filter(|_| operator);
    let wake_at = iso_ms(now_ms() + a.not_before_sec * 1_000);
    let origin_id = if a.watch {
        watch_origin(st, &me.id, &a.channel, &a.thread, chain_cause)
            .await
            .ok()?
    } else {
        None
    };
    // 데스크톱은 본문을, 폰은 `meta.wake.reason` 을 그린다 — 둘에 같은 글이 간다. 표지를 아는 앱은 표지로 그린다.
    let mut not_linked = None;
    if moving.is_some() {
        let mut c = st.write.acquire().await.ok()?;
        if crate::core::wake_origin::handed_work(&mut c, &me.id, chain_cause)
            .await
            .is_none()
        {
            let plain = a.reason.clone();
            a.reason = format!("{NOT_LINKED} · {plain}");
            not_linked = Some(plain);
        }
    }
    let mut meta = wake_meta(
        &wake_at,
        &a.reason,
        report.as_ref(),
        a.watch,
        origin_id.as_deref(),
        a.delegation.as_deref(),
    );
    // 어느 기기인지는 싣지 않는다 — 이 글은 채널의 모두가 본다.
    if moving.is_some()
        && let Some(w) = meta.get_mut("wake")
    {
        w["deviceMove"] = json!({});
        if let Some(plain) = not_linked {
            w["notLinked"] = json!({ "reason": plain });
        }
    }
    let is_dm = msg_post::channel_is_dm(&st.read, &a.channel).await.ok()?;
    let audience = audience_for(&st.read, &a.channel).await.ok()?.to_json();
    let origin = Origin {
        wake_origin: None,
        human_session: false,
        calls_as: None,
        lane_cause: None,
        ui: None,
        plan_auto_stamp: None,
        defer_inbox_events: false,
        chat_ask_rust: false,
        close_asks_after_commit: false,
        chain_cause,
        turn_id: turn.filter(|_| operator),
        meta,
        server_notice: false,
        tool_call: false,
        told: &[],
        closes_delegation: false,
        result_step: None,
        duty_cause: None,
        failed_turn: None,
        call_obligation: None,
        delegation: None,
        system: false,
        progress: false,
        wake: true,
        no_mentions: false,
        // 상한을 보고 기기를 적는 것은 대기 줄과 같은 tx 다.
        before_commit: moving.as_ref().map(|m| m as &dyn msg_post::BeforeCommit),
        service_call: false,
    };
    let post = PostBody {
        body: a.reason.clone(),
        attachment_ids: vec![],
        thread_root: Some(a.thread.clone()),
        also_in_channel: false,
    };
    let out = msg_post::post_in_tx(
        st,
        &a.channel,
        &me.id,
        me.kind == "agent",
        &post,
        None,
        &audience,
        is_dm,
        &origin,
    )
    .await
    .ok()?;
    let row = match out {
        Outcome::Rejected(r) if r.code == crate::core::device_pick::MOVE_LIMIT_CODE => {
            return Some(err(&r.code, &r.message));
        }
        Outcome::ToTs | Outcome::Replayed(_) | Outcome::Rejected(_) => {
            return None;
        }
        Outcome::BadThread => return Some(err("bad_thread", BAD_THREAD)),
        // 깨움은 첨부를 받지 않는다 — TS 는 게시 거절을 이 글자로 답한다.
        Outcome::BadAttachment => {
            return Some(err("wake_limit", "wake 메시지를 게시할 수 없다"));
        }
        Outcome::Posted { row, .. } => row,
    };
    let message: Value = serde_json::from_str(&row).ok()?;
    let message_id = message.get("id").and_then(Value::as_str)?.to_owned();
    // 여기부터는 대기 줄이 이미 커밋됐다 — TS 로 넘기면 두 번 선다.
    let Ok((id, replaced)) = schedule_tx(
        st,
        &me.id,
        &a,
        &key,
        report.as_ref(),
        &message_id,
        &wake_at,
        chain_cause,
        moving.is_some(),
    )
    .await
    else {
        return Some(err(
            "internal",
            "the wait line was posted but the wake could not be scheduled",
        ));
    };
    let wake = json!({ "id": id, "wakeAt": wake_at, "messageId": message_id }).to_string();
    let replaced = crate::core::principal_read::hide_wakes(&st.read, &me.id, cause, replaced).await;
    let replaced = if replaced.is_empty() {
        String::new()
    } else {
        format!(",\"replaced\":[{}]", replaced.join(","))
    };
    let moved = match &moving {
        None => String::new(),
        Some(m) => {
            crate::core::device_pick::audit_pick(
                &st.write,
                me,
                &me.id,
                &m.owner,
                &message_id,
                &m.devices,
                "turn.wake",
            )
            .await;
            format!(
                ",\"move\":{}",
                json!({
                    "devices": m.devices,
                    "when": "after this turn ends normally",
                    "before": "the next turn starts in a new session on that device: push your commits and write the handoff first, and stop the commands you left running here — they may keep running after this turn",
                })
            )
        }
    };
    // 행 글자는 순서를 지킨 채 공백만 걷는다 — jsonb 글자(`"id" : …`)가 아니라 TS `JSON.stringify(row)` 와 같은 꼴.
    let row = super::respond::minify(&row);
    Some(super::respond::text_result(&format!(
        "{{\"wake\":{wake},\"message\":{row}{replaced}{moved}}}"
    )))
}

#[cfg(test)]
mod tests {

    #[test]
    fn work_variants_only_add_the_work_filter() {
        let (g, w) = (sql(), work_sql());
        assert_eq!(
            w.open_watch_report_to
                .replace(" and w.work_key in ('', $3)", ""),
            g.open_watch_report_to
        );
        assert_eq!(
            w.replace_watch.replace(" and w.work_key in ('', $5)", ""),
            g.replace_watch
        );
        assert!(w.insert.contains("mandate_id, work_key)"));
        assert!(w.insert.contains("where id = $3::uuid), $5)"));
        // 골든 문장은 그대로 — 작업 칸을 모른다.
        for s in [&g.open_watch_report_to, &g.replace_watch, &g.insert] {
            assert!(!s.contains("work_key"));
        }
    }

    use super::*;

    const C: &str = "11111111-1111-1111-1111-111111111111";
    const R: &str = "22222222-2222-2222-2222-222222222222";

    #[test]
    fn parse_like_zod() {
        let ok = parse(&json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 60.0, "reason": "r", "extra": 1 })).unwrap();
        assert_eq!(ok.not_before_sec, 60);
        assert!(!ok.watch && ok.report_to.is_none() && ok.delegation.is_none());
        for bad in [
            json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 59, "reason": "r" }),
            json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 21601, "reason": "r" }),
            json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 60.5, "reason": "r" }),
            json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 60, "reason": "" }),
            json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 60, "reason": "a".repeat(201) }),
            json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 60, "reason": "r", "watch": null }),
            json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 60, "reason": "r", "reportTo": { "channelId": C } }),
            json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 60, "reason": "r", "delegationId": "x" }),
            json!({ "channelId": C, "threadRootId": "x", "notBeforeSec": 60, "reason": "r" }),
        ] {
            assert!(parse(&bad).is_none(), "{bad}");
        }
        // 200자는 UTF-16 으로 센다 — BMP 밖 글자는 2.
        assert!(parse(&json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 60, "reason": "😀".repeat(100) })).is_some());
        assert!(parse(&json!({ "channelId": C, "threadRootId": R, "notBeforeSec": 60, "reason": "😀".repeat(101) })).is_none());
        let full = parse(&json!({
            "channelId": C, "threadRootId": R, "notBeforeSec": 21600, "reason": "r", "watch": true,
            "reportTo": { "channelId": C, "threadRootId": C, "x": 1 },
            "delegationId": "AAAAAAAA-1111-1111-1111-111111111111",
        }))
        .unwrap();
        assert!(full.watch);
        assert_eq!(full.report_to, Some((C.into(), C.into())));
        assert_eq!(
            full.delegation.as_deref(),
            Some("aaaaaaaa-1111-1111-1111-111111111111")
        );
    }

    #[test]
    fn golden_sql_loads() {
        let s = sql();
        assert!(s.insert.contains("insert into agent_wake"));
        assert!(s.replace_watch.contains("w.id <> $4::uuid"));
    }

    #[test]
    fn meta_like_ts() {
        let m = wake_meta("2030-01-01T00:00:00.000Z", "r", None, false, None, None);
        assert_eq!(
            Value::Object(m),
            json!({ "kind": "wake", "wake": { "wakeAt": "2030-01-01T00:00:00.000Z", "reason": "r" } })
        );
        let rt = (C.to_owned(), R.to_owned());
        let m = wake_meta("w", "r", Some(&rt), true, Some("o"), Some("d"));
        assert_eq!(
            Value::Object(m),
            json!({ "kind": "wake", "wake": { "wakeAt": "w", "reason": "r",
                "reportTo": { "channelId": C, "threadRootId": R }, "watch": true, "origin": "o", "delegationId": "d" } })
        );
    }
}
