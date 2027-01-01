//! 사람이 설정 변경 한 건을 되돌리는 길과, 스킬을 옛 본문으로 돌리는 길.
//!
//! - 되돌릴 수 있는 것은 **볼 수 있는 기록**([`super::setting_log`])이고, 그 사람이 **지금 직접 고칠 수 있는** 대상뿐이다. 로그인한 앱에서만 된다.
//!   에이전트가 바꾸는 기능의 스위치가 꺼져 있어도 된다.
//! - 만들기·지우기·가린 칸은 되돌릴 수 없다.
//! - 두 걸음이다: 먼저 칸마다 지금 값과 견준 것을 보여 주고(`apply: false`), 고른 칸과 본 것의 해시를 받아 쓴다. 그 사이 값이 바뀌었으면 쓰지 않는다.
//! - 쓰기는 사람이 앱에서 고칠 때와 같은 문장이다. 멈춘 비밀 허락과 지워진 수신 키는 돌아오지 않는다.
//! - 되돌린 것도 기록 한 줄이고, 커밋한 뒤 원래 스레드에 한 줄을 남긴다. 그 스레드에 더는 쓸 수 없으면 줄만 빠진다.
use super::agent_create::{Edited, edit_in};
use super::audience::audience_for;
use super::automation_patch::{self, Writer};
use super::channel_members::set_member;
use super::leak_guard::LeakGuard;
use super::mcp::automation_propose::{can_post_in, parse_patch};
use super::msg_post::{Origin, Outcome, PostBody, PostState, channel_is_dm, post_in_tx};
use super::operator_stop::agent_view;
use super::setting_apply::{Ask, Done, Paused, Stop, after, lock_all, no};
use super::setting_change::{Change, Field, How, Kind, RecordError, Veil, WITHHELD, record};
use super::setting_judge::{Action, DenyWhy, person_may};
use super::shared_instructions::{audit_in, human_session};
use super::{automation_failure, automation_speaker, setting_pool, setting_skill};
use crate::auth::{Account, RequireAccount};
use crate::directory::{internal, json_err, json_ok};
use crate::lists::is_zod_uuid;
use crate::trust_proxy::TrustProxy;
use crate::write::AuditEntry;
use axum::extract::{Path, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use std::sync::Arc;

pub struct RevertState {
    pub post: PostState,
    pub guard: Option<Arc<LeakGuard>>,
    pub trust: Arc<TrustProxy>,
}

/// 되돌릴 기록.
struct Old {
    id: String,
    kind: Kind,
    action: String,
    target: String,
    fields: Map<String, Value>,
    /// 그 변경을 한 스레드.
    at: Option<(String, String)>,
}

type OldRow = (
    String,
    String,
    String,
    String,
    Value,
    Option<String>,
    Option<String>,
);

const OLD_SQL: &str = "select c.id::text, c.target_kind, c.action, c.target_id, c.fields, c.channel_id::text, c.thread_root_id::text \
       from setting_change c where c.id = $2::uuid and coalesce(c.granted_by, c.decided_by) = $1::uuid";

/// 그 뒤 같은 칸을 마지막으로 바꾼 기록 — `$2` 다음의 것만.
const LATER_SQL: &str = "select jsonb_build_object('how', c.how, 'agentId', c.agent_id, 'decidedBy', c.decided_by, \
         'createdAt', to_char(c.created_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')), c.fields -> $3 -> 'after' \
       from setting_change c join setting_change o on o.id = $2::uuid \
      where c.target_kind = o.target_kind and c.target_id = o.target_id and c.fields ? $3 \
        and (c.created_at, c.id) > (o.created_at, o.id) and coalesce(c.granted_by, c.decided_by) = $1::uuid \
      order by c.created_at desc, c.id desc limit 1";

async fn old(conn: &mut PgConnection, me: &str, id: &str) -> sqlx::Result<Option<Old>> {
    let row: Option<OldRow> = sqlx::query_as(OLD_SQL)
        .bind(me)
        .bind(id)
        .fetch_optional(conn)
        .await?;
    Ok(
        row.map(|(id, kind, action, target, fields, channel, thread)| Old {
            id,
            kind: match kind.as_str() {
                "automation" => Kind::Automation,
                "skill" => Kind::Skill,
                _ => Kind::Agent,
            },
            action,
            target,
            fields: fields.as_object().cloned().unwrap_or_default(),
            at: channel.zip(thread),
        }),
    )
}

/// 쓰는 차례의 (줄, 순서). 줄의 이름과 표시는 차례가 아니다.
fn steps(chain: &Value) -> Vec<(String, i16)> {
    let step = |l: &Value| {
        let order = i16::try_from(l["order"].as_i64()?).ok()?;
        Some((l["id"].as_str()?.to_owned(), order))
    };
    let list = chain.as_array().map(Vec::as_slice).unwrap_or_default();
    list.iter().filter_map(step).collect()
}

fn same(field: &str, a: &Value, b: &Value) -> bool {
    match field {
        "pool" => steps(a) == steps(b),
        _ => a == b,
    }
}

impl Old {
    /// 넣거나 뺀 채널과, 되돌리면 넣는 것인가.
    fn channel(&self) -> Option<(&str, bool)> {
        let f = self.fields.get("channels")?;
        let one = |k: &str| f[k].get(0).and_then(Value::as_str);
        match one("before") {
            Some(c) => Some((c, true)),
            None => one("after").map(|c| (c, false)),
        }
    }

    /// 되돌리는 일마다의 판정. 지금 값을 보이기 전에 부른다.
    async fn may(&self, conn: &mut PgConnection, me: &Account) -> Result<(), Stop> {
        let id = self.target.as_str();
        let mut acts = Vec::new();
        match self.kind {
            Kind::Skill => acts.push(Action::SkillEdit { slug: id, why: &[] }),
            Kind::Automation => acts.push(Action::AutomationEdit { id, channel: None }),
            Kind::Agent => {
                for f in self.fields.keys() {
                    acts.push(match (f.as_str(), self.channel()) {
                        ("instructions", _) => Action::AgentBehavior { agent: id },
                        ("model", _) => Action::AgentModel {
                            agent: id,
                            crosses: None,
                        },
                        ("pool", _) => Action::AgentPool {
                            agent: id,
                            crosses: None,
                        },
                        ("channels", Some((channel, true))) => {
                            Action::AgentJoin { agent: id, channel }
                        }
                        ("channels", Some((channel, false))) => {
                            Action::AgentLeave { agent: id, channel }
                        }
                        _ => Action::AgentRename { agent: id },
                    });
                }
            }
        }
        for act in acts {
            if let Err(why) = person_may(conn, me, &act).await? {
                return Err(no(why.code()));
            }
        }
        Ok(())
    }

    /// 이 변경을 다시 쓸 때 잡을 줄 — 에이전트가 바꿀 때와 같은 순서([`lock_all`])로 잡는다.
    fn locks(&self) -> Ask {
        let target = self.target.clone();
        match self.kind {
            Kind::Automation => Ask::AutomationUpdate {
                id: target,
                body: Map::new(),
            },
            Kind::Skill => Ask::SkillUpdate {
                slug: target,
                body: None,
                enabled: None,
            },
            Kind::Agent => match self.fields.get("pool") {
                Some(p) => {
                    let (ids, tiers) = steps(&p["before"]).into_iter().unzip();
                    Ask::Pool {
                        agent: target,
                        ids,
                        tiers,
                    }
                }
                None => Ask::Update {
                    agent: target,
                    body: self.fields.clone(),
                },
            },
        }
    }
}

/// 잠근 뒤 읽은 대상.
enum Cur {
    Agent,
    Automation(automation_patch::Cur),
    Skill(setting_skill::Cur),
}

struct Now {
    name: String,
    values: Map<String, Value>,
    cur: Cur,
    /// 화면에 함께 알릴 것.
    notes: Map<String, Value>,
}

async fn now(conn: &mut PgConnection, me: &Account, o: &Old) -> Result<Now, Stop> {
    let gone = || no("not_found");
    let mut values = Map::new();
    let mut notes = Map::new();
    let (name, cur) = match o.kind {
        Kind::Agent => {
            let (view, _) = agent_view(&mut *conn, &o.target).await?.ok_or_else(gone)?;
            let view: Value = serde_json::from_str(&view).map_err(|_| no("internal"))?;
            for k in ["handle", "displayName", "instructions", "model"] {
                values.insert(k.into(), view[k].clone());
            }
            if o.fields.contains_key("pool") {
                let chain = setting_pool::chain_json(conn, &o.target, &me.id).await?;
                values.insert("pool".into(), chain);
            }
            if let Some((channel, _)) = o.channel() {
                let there: bool = sqlx::query_scalar(
                    "select exists (select 1 from channel_member where channel_id = $1::uuid and account_id = $2::uuid)",
                )
                .bind(channel)
                .bind(&o.target)
                .fetch_one(&mut *conn)
                .await?;
                let list = if there { json!([channel]) } else { json!([]) };
                values.insert("channels".into(), list);
            } else {
                let paused: i64 = sqlx::query_scalar(
                    "select count(*) from secret_grant where agent_id = $1::uuid and suspended_at is not null",
                )
                .bind(&o.target)
                .fetch_one(&mut *conn)
                .await?;
                notes.insert("pausedGrants".into(), json!(paused));
            }
            (
                view["handle"].as_str().unwrap_or_default().to_owned(),
                Cur::Agent,
            )
        }
        Kind::Automation => {
            let c = automation_patch::load(conn, &o.target, &me.id).await?;
            let c = c.ok_or_else(gone)?;
            for (k, v) in [
                ("name", json!(c.name)),
                ("body", json!(c.body)),
                ("trigger", c.trigger.clone()),
                ("channelId", json!(c.channel)),
                ("debounceSec", json!(c.debounce)),
                ("enabled", json!(c.enabled)),
            ] {
                values.insert(k.into(), v);
            }
            // 본문을 되돌리면 그 글은 이 사람의 것이 된다 — 화면이 바뀐 줄이 아니라 본문 전부를 보인다.
            let takes = o.fields.contains_key("body")
                && automation_speaker::get(conn, &o.target).await?.is_some();
            notes.insert("speaksAsOwner".into(), json!(takes));
            (c.name.clone(), Cur::Automation(c))
        }
        Kind::Skill => {
            if !setting_skill::ready() {
                return Err(no("skill_change_unavailable"));
            }
            let c = setting_skill::load(conn, &o.target).await?;
            let c = c.ok_or_else(gone)?;
            values.insert("body".into(), json!(c.body));
            values.insert("enabled".into(), json!(c.on));
            if let Some(f) = o.fields.get("body") {
                let known = f["before"].is_string() && f["before"].as_str() == c.last.as_deref();
                notes.insert("confirmsSkill".into(), json!(c.confirmed || known));
            }
            (o.target.clone(), Cur::Skill(c))
        }
    };
    Ok(Now {
        name,
        values,
        cur,
        notes,
    })
}

/// 고른 칸을 옛 값으로 쓴다. 바뀐 칸의 앞뒤를 준다.
async fn write(
    conn: &mut PgConnection,
    me: &Account,
    o: &Old,
    now: &Now,
    want: Map<String, Value>,
    done: &mut Done,
) -> Result<Vec<Field<'static>>, Stop> {
    let field = |name, before, after| Field {
        name,
        before,
        after,
    };
    let id = o.target.as_str();
    match &now.cur {
        Cur::Agent => {
            if want.contains_key("channels") {
                let (channel, add) = o.channel().ok_or_else(|| no("not_revertible"))?;
                if !set_member(conn, channel, id, add).await?.map_err(no)? {
                    return Err(no("no_change"));
                }
                done.moves.push((channel.to_owned(), id.to_owned(), add));
                let after = if add { json!([channel]) } else { json!([]) };
                return Ok(vec![field(
                    "channels",
                    now.values["channels"].clone(),
                    after,
                )]);
            }
            if let Some(chain) = want.get("pool") {
                let (ids, tiers): (Vec<String>, Vec<i16>) = steps(chain).into_iter().unzip();
                let before = setting_pool::chain(conn, id, &me.id).await?;
                let wrote =
                    setting_pool::write(conn, (me, true), &me.id, id, &before, &ids, &tiers)
                        .await?;
                let wrote = wrote.map_err(no)?.ok_or_else(|| no("no_change"))?;
                let after = setting_pool::chain_json(conn, id, &me.id).await?;
                done.paused += wrote.paused;
                done.line_stops = wrote.stopped;
                let moved = wrote.moved.into_iter().map(|l| (id.to_owned(), l));
                done.lines.extend(moved);
                return Ok(vec![field("pool", before.json, after)]);
            }
            let Edited {
                before,
                after,
                fields,
                stopped,
            } = edit_in(conn, me, true, id, &want).await?.map_err(no)?;
            done.paused += stopped.n;
            if !stopped.ids.is_empty() {
                done.pauses.push(Paused {
                    fields,
                    stopped: stopped.ids,
                });
            }
            // 표시 이름은 이름을 따라 바뀌기도 한다 — 고른 칸이 아니라 앞뒤가 다른 칸을 적는다.
            Ok(["handle", "displayName", "instructions", "model"]
                .into_iter()
                .map(|k| field(k, before[k].clone(), after[k].clone()))
                .collect())
        }
        Cur::Automation(cur) => {
            let p = parse_patch(&Value::Object(want.clone())).ok_or_else(|| no("bad_request"))?;
            if p.enabled == Some(true) && !cur.approved {
                return Err(no("not_approved"));
            }
            // 끄기만 하는 것은 채널이 닫혔어도 된다.
            if !(want.len() == 1 && p.enabled == Some(false)) {
                let channel = p.channel.as_ref().unwrap_or(&cur.channel);
                if !can_post_in(conn, &me.id, channel).await? {
                    return Err(no("channel_not_open"));
                }
                let trigger = p.trigger.as_ref().unwrap_or(&cur.trigger);
                if let Some(r) = automation_failure::check_in(conn, &me.id, trigger).await? {
                    return Err(no(r.code()));
                }
            }
            let by = Writer::Person { session: true };
            let wrote = automation_patch::write_in(conn, id, &me.id, cur, &p, by).await?;
            done.ended = wrote.map_err(|_| no("bad_request"))?.ended;
            Ok([
                "name",
                "body",
                "trigger",
                "channelId",
                "debounceSec",
                "enabled",
            ]
            .into_iter()
            .filter_map(|k| Some(field(k, now.values[k].clone(), want.get(k)?.clone())))
            .collect())
        }
        Cur::Skill(cur) => {
            let body = want.get("body").and_then(Value::as_str);
            let on = want.get("enabled").and_then(Value::as_bool);
            setting_skill::put_back(conn, id, cur, &me.id, (body, on), false).await?;
            Ok(["body", "enabled"]
                .into_iter()
                .filter_map(|k| Some(field(k, now.values[k].clone(), want.get(k)?.clone())))
                .collect())
        }
    }
}

/// 되돌리기로 정한 것 — 고른 칸과, 화면에 보인 값들의 해시.
struct Pick {
    fields: Vec<String>,
    digest: String,
}

enum Out {
    Shown(Value),
    Done {
        answer: Value,
        done: Box<Done>,
        name: String,
        at: Option<(String, String)>,
    },
}

async fn run(
    conn: &mut PgConnection,
    me: &Account,
    ip: Option<&str>,
    guard: Option<&LeakGuard>,
    id: &str,
    pick: Option<&Pick>,
) -> Result<Out, Stop> {
    let o = old(conn, &me.id, id)
        .await?
        .ok_or_else(|| no("not_found"))?;
    if o.action.ends_with(".created") || o.action.ends_with(".deleted") {
        return Err(no("not_revertible"));
    }
    lock_all(conn, &[o.locks()]).await?;
    o.may(conn, me).await?;
    let now = now(conn, me, &o).await?;
    let veil = Veil::load(conn, guard).await?;

    let mut shown = Map::new();
    let mut seen = vec![json!(o.id)];
    let mut open: Map<String, Value> = Map::new();
    for (k, f) in &o.fields {
        let (Some(before), Some(after), Some(cur)) =
            (f.get("before"), f.get("after"), now.values.get(k))
        else {
            shown.insert(k.clone(), json!({ "state": WITHHELD }));
            continue;
        };
        seen.push(json!([k, cur]));
        let state = match (same(k, cur, before), same(k, cur, after)) {
            (true, _) => "reverted",
            (_, true) => "same",
            _ => "changed",
        };
        let mut v = json!({ "state": state, "before": before, "after": after });
        if state == "changed" {
            match veil.hides(cur) {
                true => v["nowWithheld"] = json!(true),
                false => v["now"] = cur.clone(),
            }
            let later: Option<(Value, Option<Value>)> = sqlx::query_as(LATER_SQL)
                .bind(&me.id)
                .bind(&o.id)
                .bind(k)
                .fetch_optional(&mut *conn)
                .await?;
            // 그 기록 뒤에 앱에서 또 고쳤으면 누가 바꿨는지 모른다.
            if let Some((who, _)) =
                later.filter(|(_, a)| a.as_ref().is_some_and(|a| same(k, a, cur)))
            {
                v["nowBy"] = who;
            }
        }
        if state != "reverted" {
            open.insert(k.clone(), before.clone());
        }
        shown.insert(k.clone(), v);
    }
    let digest = super::merge_approval_peek::sha256_hex(&Value::from(seen).to_string());
    let Some(pick) = pick else {
        let mut v = json!({ "id": o.id, "fields": shown, "digest": digest });
        v.as_object_mut().expect("object").extend(now.notes.clone());
        return Ok(Out::Shown(v));
    };
    if pick.digest != digest {
        return Err(no("settings_changed"));
    }
    let mut want = Map::new();
    for k in &pick.fields {
        let v = open.get(k).ok_or_else(|| no("not_revertible"))?;
        // 저장된 비밀이 든 본문은 모든 에이전트에게 깔린다.
        if o.kind == Kind::Skill && veil.hides(v) {
            return Err(no("secret_in_value"));
        }
        want.insert(k.clone(), v.clone());
    }

    let batch: String = sqlx::query_scalar("select gen_random_uuid()::text")
        .fetch_one(&mut *conn)
        .await?;
    let mut done = Done {
        batch: batch.clone(),
        ..Done::default()
    };
    let fields = write(conn, me, &o, &now, want, &mut done).await?;
    let action = match (o.kind, o.channel()) {
        (Kind::Agent, Some((_, true))) => "channel.member.added",
        (Kind::Agent, Some((_, false))) => "channel.member.removed",
        (Kind::Agent, None) => "agent.updated",
        (Kind::Automation, _) => "automation.updated",
        (Kind::Skill, _) => "skill.updated",
    };
    let change = Change {
        batch: &batch,
        action,
        kind: o.kind,
        target: &o.target,
        fields,
    };
    let how = How::Reverted {
        by: &me.id,
        change: &o.id,
    };
    let made = record(conn, &veil, how, change)
        .await
        .map_err(|e| match e {
            RecordError::Empty => no("no_change"),
            RecordError::Field(_) => no("internal"),
            RecordError::Db(e) => e.into(),
        })?;
    let names: Vec<&String> = made
        .fields
        .as_object()
        .into_iter()
        .flatten()
        .map(|f| f.0)
        .collect();
    let entry = AuditEntry {
        action: "setting_change.reverted",
        actor_id: Some(&me.id),
        actor_handle: Some(&me.handle),
        target: Some(&o.target),
        ip,
        detail: json!({ "settingChange": made.id, "reverts": o.id, "fields": names }),
    };
    audit_in(conn, entry).await?;
    let name = match veil.hides(&json!(now.name)) {
        true => "•••".to_owned(),
        false => now.name,
    };
    Ok(Out::Done {
        answer: json!({ "changeId": made.id, "batchId": batch, "pausedNow": done.paused }),
        done: Box::new(done),
        name,
        at: o.at,
    })
}

/// 원래 스레드에 남기는 한 줄. 아무도 부르지 않는다.
async fn tell(
    st: &PostState,
    me: &Account,
    (channel, thread): (String, String),
    batch: &str,
    name: &str,
) -> sqlx::Result<()> {
    if !can_post_in(&mut *st.write.acquire().await?, &me.id, &channel).await? {
        return Ok(());
    }
    let audience = audience_for(&st.write, &channel).await?.to_json();
    let is_dm = channel_is_dm(&st.write, &channel).await?;
    let meta = json!({
        "settingChange": { "batchId": batch },
        "i18n": { "key": "system.setting.reverted", "args": { "actorId": me.id, "names": name } },
    });
    let input = PostBody {
        body: format!("설정을 되돌렸습니다: {name}"),
        attachment_ids: Vec::new(),
        thread_root: Some(thread),
        also_in_channel: false,
    };
    let origin = Origin {
        meta: meta.as_object().cloned().unwrap_or_default(),
        system: true,
        server_notice: true,
        no_mentions: true,
        ..Origin::default()
    };
    let out = post_in_tx(
        st, &channel, &me.id, false, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    if !matches!(out, Outcome::Posted { .. }) {
        eprintln!("core: setting revert line not posted");
    }
    Ok(())
}

async fn revert(
    st: Arc<RevertState>,
    me: Account,
    ip: Option<String>,
    id: String,
    pick: Option<Pick>,
) -> Result<Value, Stop> {
    let mut tx = st.post.write.begin().await?;
    let guard = st.guard.as_deref();
    let out = run(&mut tx, &me, ip.as_deref(), guard, &id, pick.as_ref()).await;
    let (answer, done, name, at) = match out {
        Ok(Out::Shown(v)) => return Ok(v),
        Ok(Out::Done {
            answer,
            done,
            name,
            at,
        }) => (answer, done, name, at),
        // 이름을 두고 동시에 다툰 경우.
        Err(Stop::Db(e))
            if e.as_database_error()
                .is_some_and(|d| d.is_unique_violation()) =>
        {
            return Err(no("handle_taken"));
        }
        Err(e) => return Err(e),
    };
    tx.commit().await?;
    after(&st.post, &me, &done).await;
    if let Some(at) = at
        && let Err(e) = tell(&st.post, &me, at, &done.batch, &name).await
    {
        eprintln!(
            "core: setting revert applied but its line failed ({})",
            crate::db_trace::kind(&e)
        );
    }
    Ok(answer)
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn refused(s: Stop) -> Response {
    let r = match s {
        Stop::Db(e) => return internal(e),
        Stop::No(r) => r,
    };
    let (status, code) = match r.code {
        "not_found" => (StatusCode::NOT_FOUND, "not_found"),
        c if c == DenyWhy::GrantorCannot.code() => (StatusCode::FORBIDDEN, "forbidden"),
        c => (StatusCode::CONFLICT, c),
    };
    json_err(status, code, "nothing was changed")
}

fn needs_human() -> Response {
    json_err(
        StatusCode::FORBIDDEN,
        "human_session_required",
        "only a signed-in human can undo a setting change",
    )
}

fn bad(message: &str) -> Response {
    json_err(StatusCode::BAD_REQUEST, "bad_request", message)
}

/// 본문 `{ "apply": false }` 또는 `{ "apply": true, "fields": […], "digest": "…" }`.
fn asked(v: &Value) -> Option<Option<Pick>> {
    if !v["apply"].as_bool()? {
        return Some(None);
    }
    let fields = v["fields"].as_array().filter(|a| !a.is_empty())?;
    let fields: Option<Vec<String>> = fields
        .iter()
        .map(|f| f.as_str().map(str::to_owned))
        .collect();
    Some(Some(Pick {
        fields: fields?,
        digest: v["digest"].as_str()?.to_owned(),
    }))
}

/// `POST /setting-changes/{id}/revert` — `apply` 가 거짓이면 칸마다 지금과 견준 것과 해시를 준다. 참이면 고른 칸을 바꾸기 전 값으로 쓴다.
async fn revert_route(
    State(st): State<Arc<RevertState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    if !super::mcp::settings::ready() {
        return json_err(
            StatusCode::SERVICE_UNAVAILABLE,
            "revert_unavailable",
            "this server cannot undo setting changes yet",
        );
    }
    let (parts, body) = req.into_parts();
    let body = match super::ask::read_bytes(&parts.headers, body).await {
        Ok((_, v)) => v.unwrap_or(Value::Null),
        Err(r) => return r,
    };
    let Some(pick) = asked(&body) else {
        return bad("send apply, and with apply the fields to undo and the digest that was shown");
    };
    if !is_zod_uuid(&id) {
        return refused(no("not_found"));
    }
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    // 요청이 끊겨도 시작한 되돌리기는 알림까지 끝낸다.
    let job = async move { Ok(revert(st, me, ip, id, pick).await) };
    match super::agent_disable::detached(job).await {
        Some(Ok(Ok(v))) => no_store(json_ok(v.to_string())),
        Some(Ok(Err(s))) => refused(s),
        Some(Err(e)) => internal(e),
        None => internal(sqlx::Error::WorkerCrashed),
    }
}

// ───────────────────────── 스킬의 이전 판 ─────────────────────────

const VERSIONS_SQL: &str = "select jsonb_build_object('body', s.body, 'unconfirmed', s.unconfirmed_at is not null, 'confirmedBody', s.confirmed_body, \
         'revisions', coalesce((select jsonb_agg(jsonb_build_object('id', r.id, 'body', r.body, 'writtenBy', r.written_by, \
             'writtenAt', to_char(r.written_at at time zone 'utc', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')) order by r.id desc) \
           from workspace_skill_revision r where r.slug = s.slug), '[]'::jsonb)) \
       from workspace_skill s where s.slug = $1";

async fn skill_may(conn: &mut PgConnection, me: &Account, slug: &str) -> Result<(), Stop> {
    if !setting_skill::ready() {
        return Err(no("skill_change_unavailable"));
    }
    let act = Action::SkillEdit { slug, why: &[] };
    person_may(conn, me, &act).await?.map_err(|d| no(d.code()))
}

/// `GET /skills/{slug}/versions` — 지금 본문, 마지막으로 확인된 본문, 덮인 판들. 스킬을 정하는 관리자만.
async fn versions(
    State(st): State<Arc<RevertState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(slug): Path<String>,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    let read = async {
        let mut conn = st.post.write.acquire().await?;
        skill_may(&mut conn, &me, &slug).await?;
        let v: Option<Value> = sqlx::query_scalar(VERSIONS_SQL)
            .bind(&slug)
            .fetch_optional(&mut *conn)
            .await?;
        v.ok_or_else(|| no("not_found"))
    };
    match read.await {
        Ok(v) => no_store(json_ok(v.to_string())),
        Err(s) => refused(s),
    }
}

async fn restore(
    st: &RevertState,
    me: &Account,
    ip: Option<&str>,
    slug: &str,
    (seen, body): (&str, &str),
) -> Result<(), Stop> {
    let mut tx = st.post.write.begin().await?;
    let cur = setting_skill::load(&mut tx, slug).await?;
    let cur = cur.ok_or_else(|| no("not_found"))?;
    skill_may(&mut tx, me, slug).await?;
    let known: bool = sqlx::query_scalar(
        "select exists (select 1 from workspace_skill_revision where slug = $1 and body = $2)",
    )
    .bind(slug)
    .bind(body)
    .fetch_one(&mut *tx)
    .await?;
    if cur.body != seen || !(known || cur.last.as_deref() == Some(body)) {
        return Err(no("skill_changed"));
    }
    if body == seen {
        return Err(no("no_change"));
    }
    let veil = Veil::load(&mut tx, st.guard.as_deref()).await?;
    if veil.hides(&json!(body)) {
        return Err(no("secret_in_value"));
    }
    setting_skill::put_back(&mut tx, slug, &cur, &me.id, (Some(body), None), true).await?;
    let entry = AuditEntry {
        action: "skill.restored",
        actor_id: Some(&me.id),
        actor_handle: Some(&me.handle),
        target: Some(slug),
        ip,
        detail: json!({}),
    };
    audit_in(&mut tx, entry).await?;
    tx.commit().await?;
    Ok(())
}

/// `POST /skills/{slug}/restore` `{ "seen": "지금 본문", "body": "돌아갈 본문" }` — 남아 있는 판으로 돌린다. 본문 전부를 보고 고른 것이라 확인된
/// 본문이 된다.
async fn restore_route(
    State(st): State<Arc<RevertState>>,
    RequireAccount(me, auth): RequireAccount,
    Path(slug): Path<String>,
    req: Request,
) -> Response {
    if !human_session(&me, &auth) {
        return needs_human();
    }
    let (parts, body) = req.into_parts();
    let v = match super::ask::read_bytes(&parts.headers, body).await {
        Ok((_, v)) => v.unwrap_or(Value::Null),
        Err(r) => return r,
    };
    let (Some(seen), Some(body)) = (v["seen"].as_str(), v["body"].as_str()) else {
        return bad("send the text that was shown and the text to go back to");
    };
    let ip = crate::writes_settings::ip_of(&parts, &st.trust);
    match restore(&st, &me, ip.as_deref(), &slug, (seen, body)).await {
        Ok(()) => json_ok(json!({ "slug": slug }).to_string()),
        Err(s) => refused(s),
    }
}

pub fn routes(
    st: RevertState,
    auth: crate::auth::AuthPools,
    cors: Arc<crate::cors::Cors>,
) -> crate::route_table::Routes<()> {
    use crate::route_table::Table;
    let t = Table::<Arc<RevertState>>::new()
        .post("/setting-changes/{id}/revert", revert_route)
        .get("/skills/{slug}/versions", versions)
        .post("/skills/{slug}/restore", restore_route)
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
        router: t.router.with_state(Arc::new(st)),
        http: t.http,
        sockets: t.sockets,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chain_is_the_lines_and_their_order_only() {
        let a = json!([{ "id": "x", "order": 1, "name": "old", "side": "company" }, { "id": "y", "order": 1 }]);
        let b = json!([{ "id": "x", "order": 1, "name": "new" }, { "id": "y", "order": 1 }]);
        let c = json!([{ "id": "x", "order": 1 }, { "id": "y", "order": 2 }]);
        assert!(same("pool", &a, &b) && !same("pool", &a, &c) && !same("body", &a, &b));
    }

    #[test]
    fn undoing_needs_the_fields_and_what_was_shown() {
        assert!(asked(&json!({ "apply": false })).is_some_and(|p| p.is_none()));
        for bad in [
            json!({}),
            json!({ "apply": true }),
            json!({ "apply": true, "fields": [], "digest": "d" }),
            json!({ "apply": true, "fields": [1], "digest": "d" }),
            json!({ "apply": true, "fields": ["body"] }),
        ] {
            assert!(asked(&bad).is_none(), "{bad}");
        }
    }
}
