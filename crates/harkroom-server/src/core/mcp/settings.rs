//! MCP `settings.get`·`settings.change` — 사람이 지정한 에이전트가 다른 에이전트의 설정을 읽고 바꾼다. 판정과 적용은
//! [`crate::core::setting_apply`] 가 하고, 여기는 인자와 답의 모양만 맡는다.
//!
//! - 두 도구는 스위치 `HARKROOM_SETTING_CHANGE` 가 켜졌을 때만 목록에 실린다. 꺼져 있을 때 부르면 `setting_change_off` 다.
//! - 턴은 오퍼레이터가 붙인 원인 글과 기기로만 안다. 인자로는 받지 않고, 오퍼레이터를 거치지 않은 요청은 `no_live_turn` 이다.
//! - 답에는 가린 값만 싣는다. 오류 문구에 받은 값을 되비추지 않는다.
use super::tools::err;
use crate::auth::Account;
use crate::core::leak_guard::LeakGuard;
use crate::core::msg_post::PostState;
use crate::core::setting_apply::{Caller, Done, Refused, apply, id_key, parse};
use crate::core::setting_change::Veil;
use crate::core::setting_judge::reader;
use crate::core::setting_pool;
use crate::lists::is_zod_uuid;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const GET: &str = "settings.get";
pub const CHANGE: &str = "settings.change";

static READY: AtomicBool = AtomicBool::new(false);

/// 기동 때 적용에 드는 권한이 다 있으면 부른다.
pub fn enable() {
    READY.store(true, Ordering::Release);
}

/// 설정을 쓰는 권한이 다 있나. 스위치는 보지 않는다.
pub(crate) fn ready() -> bool {
    READY.load(Ordering::Acquire)
}

fn on() -> bool {
    ready() && crate::core::setting_delegate::on()
}

fn tools() -> String {
    let id = |d: &str| json!({ "type": "string", "format": "uuid", "description": d });
    let text =
        |max: usize, d: &str| json!({ "type": "string", "maxLength": max, "description": d });
    let tool = |name: &str, about: &str, schema: Value| json!({ "name": name, "description": about, "inputSchema": schema, "execution": { "taskSupport": "forbidden" } });
    let get = tool(
        GET,
        "설정을 바꿀 수 있는 에이전트를 읽는다 — 사람이 지정한 에이전트가, 그 사람의 요청으로 도는 턴에서만. agentId 를 주면 그 에이전트의 지시문과 쓰는 차례(pool), 넣을 수 있는 줄(lines)까지 준다. side 는 회사(company)·개인(personal) 표시이고 null 은 표시 없음이다. 비밀로 보이는 값은 withheld 로 가린다",
        json!({ "type": "object", "properties": {
            "agentId": id("하나만 자세히 볼 에이전트"),
            "automations": { "type": "boolean", "description": "true 면 에이전트 대신 그 사람의 자동화 목록을 준다" },
            "automationId": id("하나만 본문까지 볼 자동화"),
            "skills": { "type": "boolean", "description": "true 면 스킬 목록을 준다" },
            "skillSlug": text(40, "하나만 본문까지 볼 스킬"),
        }, "additionalProperties": false }),
    );
    let change = tool(
        CHANGE,
        "에이전트를 만들고(create), 이름·지시문·모델을 고치고(update), 채널에 넣고(join) 뺀다(leave). 쓰는 차례(pool)는 groups 로 통째로 바꾼다 — 빠진 줄은 목록에서 빠진다. 회사와 개인을 넘거나 표시가 없으면 승인 카드로 간다. 지우기(delete)는 언제나 승인 카드로 가고 한 부름에 하나만 된다. 자동화도 만들고(automation.create) 고치고 켜고 끄고(automation.update 의 enabled) 지운다(automation.delete — 언제나 승인 카드, 한 부름에 하나). 자동화의 주인은 너를 지정한 사람이고, 바로 만들거나 고친 자동화의 글은 네 이름으로 나간다. 자동화를 고치면 기다리던 수정 제안은 거둬진다. 스킬도 만들고(skill.create) 고치고 켜고 끄고(skill.update) 지운다(skill.delete — 언제나 승인 카드, 한 부름에 하나). 바로 쓴 스킬은 곧 모든 에이전트에게 깔리지만, 너처럼 설정을 맡은 에이전트에게는 사람이 확인한 뒤에 깔린다. 도구를 허락하는 머리말(name·description 말고 다른 칸)이나 실행되는 명령이 든 스킬은 승인 카드로 간다. 사람이 지정한 에이전트만 쓴다. changes 는 전부 적용되거나 하나도 적용되지 않는다. 적용하면 이 스레드에 한 줄이 남으니 같은 내용을 따로 알리지 않는다. needs_approval 은 사람의 승인이 있어야 하는 변경이다 — cardMessageId 가 있으면 이 스레드에 카드가 섰고, 승인하면 서버가 적용하므로 다시 부르지 않는다. 비밀을 가진 에이전트의 지시문을 바꾸면 비밀 주인이 다시 승인할 때까지 그 비밀이 멈춘다. 비밀 값은 적지 않는다",
        json!({
            "type": "object",
            "properties": { "changes": {
                "type": "array", "minItems": 1, "maxItems": crate::core::setting_apply::MAX_CHANGES,
                "items": {
                    "type": "object",
                    "properties": {
                        "op": { "type": "string", "enum": ["create", "update", "join", "leave", "pool", "delete", "automation.create", "automation.update", "automation.delete", "skill.create", "skill.update", "skill.delete"] },
                        "agentId": id("update·join·leave·pool·delete 의 대상"),
                        "channelId": id("join·leave 의 채널, 자동화의 글이 설 채널"),
                        "automationId": id("automation.update·automation.delete 의 대상"),
                        "name": text(100, "자동화 이름"),
                        "body": { "type": "string", "description": "자동화가 보낼 글 전체 — 에이전트를 부르려면 @이름 을 적는다. 스킬이면 SKILL.md 전체(8000자까지)" },
                        "slug": text(40, "스킬 이름 — 소문자·숫자·하이픈 2~40자, harkroom- 으로 시작하지 않는다"),
                        "trigger": { "type": "object", "description": "자동화의 시작 조건 — automation.propose 의 trigger 와 같은 꼴" },
                        "debounceSec": { "type": ["integer", "null"], "minimum": 0, "maximum": 3600, "description": "밖에서 오는 이벤트를 모으는 초" },
                        "enabled": { "type": "boolean", "description": "automation.update·skill.update 에서 켜고 끈다" },
                        "handle": text(64, "create 에 필수"),
                        "displayName": text(64, "create 에 필수"),
                        "instructions": text(8000, "지시문 전체 — 있던 글을 덮는다"),
                        "model": { "type": ["string", "null"], "maxLength": 64, "description": "null 이면 하네스의 기본 모델" },
                        "groups": { "type": "array", "maxItems": 64, "description": "pool 에 필수 — 줄 id 의 묶음들. 앞 묶음부터 쓰고, 한 묶음 안에서는 서버가 고른다", "items": { "type": "array", "items": { "type": "string", "format": "uuid" } } },
                        "channels": { "type": "array", "items": { "type": "string", "format": "uuid" }, "maxItems": 20, "description": "create 에서 바로 넣을 채널" },
                    },
                    "required": ["op"], "additionalProperties": false,
                },
            } },
            "required": ["changes"], "additionalProperties": false,
        }),
    );
    format!("{get},{change},")
}

/// `tools/list` 의 글자 — 켜져 있으면 두 도구를 더한 것, 꺼져 있으면 받은 그대로.
pub fn tools_list(list: Option<&'static str>) -> Option<&'static str> {
    if !on() { list } else { list.map(with_tools) }
}

/// 받는 목록은 프로세스에 몇 벌뿐이다 — 한 벌에 한 번만 짓는다.
fn with_tools(list: &'static str) -> &'static str {
    static MADE: Mutex<Option<HashMap<usize, &'static str>>> = Mutex::new(None);
    let mut made = MADE.lock().unwrap_or_else(|p| p.into_inner());
    made.get_or_insert_default()
        .entry(list.as_ptr() as usize)
        .or_insert_with(|| match list.split_once("\"tools\":[") {
            Some((head, tail)) => {
                Box::leak(format!("{head}\"tools\":[{}{tail}", tools()).into_boxed_str())
            }
            None => list,
        })
}

fn answer(v: &Value) -> String {
    super::respond::text_result(&v.to_string())
}

fn refused(r: &Refused) -> String {
    let message = match r.code {
        "needs_approval" if r.card.is_some() => {
            "nothing was applied yet: an approval card is waiting in this thread, and approving it applies the change. Do not call again; you are woken when the card is answered"
        }
        "denied" => "nothing was applied: the person denied this same change less than an hour ago",
        "too_many_cards" => "nothing was applied: too many approval cards are already waiting",
        "secret_in_value" => {
            "nothing was applied: a new value or the name of the target holds a stored secret or could not be checked"
        }
        "key_needs_person" => {
            "nothing was applied: a key entered in the app can only be added or removed there by its owner; its order can be changed here"
        }
        "pool_not_on_device" => {
            "nothing was applied: that pool is not on a device this agent runs on"
        }
        "line_not_allowed" => {
            "nothing was applied: no such line, or the person who chose this agent may not add it"
        }
        "not_approved" => {
            "nothing was applied: this automation is still a proposal; its owner decides it in the app"
        }
        "agent_not_in_channel" => {
            "nothing was applied: the automation would post under your name, and you cannot post in that channel"
        }
        "channel_not_open" => {
            "nothing was applied: the person who chose this agent cannot post in that channel"
        }
        "skill_not_approved" => {
            "nothing was applied: this skill is still a proposal; a person decides it in the app"
        }
        "slug_taken" => {
            "nothing was applied: a skill with this slug exists; use skill.update, or another slug"
        }
        "reserved_slug" => {
            "nothing was applied: slugs starting with harkroom- are reserved for built-in skills"
        }
        "skill_change_unavailable" => {
            "nothing was applied: this server cannot apply skill changes; use skill.propose"
        }
        "automation_change_unavailable" => {
            "nothing was applied: this server cannot apply automation changes; use automation.propose"
        }
        "cannot_delete_self" => "nothing was applied: an agent cannot delete itself",
        "needs_approval" => {
            "nothing was applied: this change needs the approval of the person who chose this agent"
        }
        "no_change" => "nothing to change: the settings already have these values",
        "not_delegate" => "nothing was applied: this agent may not change Harkroom settings",
        "grantor_cannot" => {
            "nothing was applied: the person who chose this agent may not do this either"
        }
        _ => "nothing was applied",
    };
    let mut e = json!({ "code": r.code, "message": message });
    if let Some(at) = r.at {
        e["change"] = json!(at);
    }
    if let Some(why) = r.why {
        e["why"] = json!(why);
    }
    if let Some(card) = &r.card {
        e["cardMessageId"] = json!(card);
    }
    answer(&json!({ "error": e }))
}

fn done(d: &Done) -> String {
    let applied: Vec<Value> = d
        .applied
        .iter()
        .map(|a| {
            let mut v = json!({ "changeId": a.id, "action": a.action, "fields": a.fields });
            v[id_key(a.kind)] = json!(a.target);
            v
        })
        .collect();
    answer(
        &json!({ "ok": true, "batchId": d.batch, "applied": applied, "pausedSecretGrants": d.paused }),
    )
}

/// 지정한 사람 `$1` 이 고칠 수 있는 에이전트 — 관리자(`$2`)면 모두, 아니면 자기 것. `$3` 이 있으면 그 하나. 채널은 그 사람이 볼 수 있는 것만 싣는다.
fn agents_sql() -> String {
    format!(
        "select a.id::text, a.handle, a.display_name, c.model, c.instructions, \
                coalesce((select array_agg(ch.id::text order by ch.id) from channel_member cm join channel ch on ch.id = cm.channel_id \
                   join account g on g.id = $1::uuid \
                  where cm.account_id = a.id and ch.kind = 'standard' and (ch.visibility = 'public' or exists ( \
                        select 1 from channel_member o where o.channel_id = ch.id and o.account_id = g.id))), '{{}}') \
           from account a join agent_config c on c.account_id = a.id \
          where a.kind = 'agent' and a.deleted_at is null and ($2 or c.owner_account_id = $1::uuid) \
            and ($3::uuid is null or a.id = $3::uuid) \
          order by a.handle limit {MAX_AGENTS}"
    )
}

const MAX_AGENTS: usize = 200;

/// 지정한 사람 `$1` 의 자동화. 수신 키 칸은 고르지 않는다.
const AUTOMATIONS_SQL: &str = "select id::text, name, channel_id::text, trigger, debounce_sec, enabled, approved_at is not null, paused_reason, body \
       from automation where owner_id = $1::uuid and deleted_at is null and ($2::uuid is null or id = $2::uuid) \
      order by created_at, id limit 200";

type AutomationRow = (
    String,
    String,
    String,
    Value,
    Option<i32>,
    bool,
    bool,
    Option<String>,
    String,
);

/// 무엇을 읽나.
#[derive(Debug, Clone, Copy)]
enum What<'a> {
    Agents(Option<&'a str>),
    Automations(Option<&'a str>),
    Skills(Option<&'a str>),
}

/// 스킬 — 확인을 기다리면 `confirmed` 가 거짓이다.
const SKILLS_SQL: &str = "select slug, body, approved_at is not null, disabled_at is null, unconfirmed_at is null \
       from workspace_skill where $1::text is null or slug = $1 order by slug limit 500";

type AgentRow = (String, String, String, Option<String>, String, Vec<String>);

async fn read(
    st: &PostState,
    guard: Option<&LeakGuard>,
    who: &Caller,
    what: What<'_>,
) -> sqlx::Result<String> {
    let mut tx = st.write.begin().await?;
    let grantor = match reader(&mut tx, &who.turn()).await? {
        Ok(g) => g,
        Err(code) => {
            let asked = ["not_asked", "others_spoke"].contains(&code);
            return Ok(refused(&Refused {
                at: None,
                code: if asked { "needs_approval" } else { code },
                why: asked.then_some(code),
                card: None,
            }));
        }
    };
    let veil = Veil::load(&mut tx, guard).await?;
    let only = match what {
        What::Agents(only) => only,
        What::Automations(only) => {
            let rows: Vec<AutomationRow> = sqlx::query_as(AUTOMATIONS_SQL)
                .bind(&grantor.id)
                .bind(only)
                .fetch_all(&mut *tx)
                .await?;
            tx.rollback().await?;
            if only.is_some() && rows.is_empty() {
                return Ok(err("not_found", "no such automation"));
            }
            let show = |v: Value| match veil.hides(&v) {
                true => json!({ "withheld": true }),
                false => v,
            };
            let list: Vec<Value> = rows
                .into_iter()
                .map(|(id, name, channel, trigger, debounce, enabled, approved, paused, body)| {
                    let mut v = json!({
                        "automationId": id, "name": show(json!(name)), "channelId": channel, "trigger": show(trigger),
                        "debounceSec": debounce, "enabled": enabled, "approved": approved, "pausedReason": paused,
                    });
                    if only.is_some() {
                        v["body"] = show(json!(body));
                    }
                    v
                })
                .collect();
            return Ok(answer(&json!({ "automations": list })));
        }
        What::Skills(only) => {
            let rows: Vec<(String, String, bool, bool, bool)> = sqlx::query_as(SKILLS_SQL)
                .bind(only)
                .fetch_all(&mut *tx)
                .await?;
            tx.rollback().await?;
            if only.is_some() && rows.is_empty() {
                return Ok(err("not_found", "no such skill"));
            }
            let list: Vec<Value> = rows
                .into_iter()
                .map(|(slug, body, approved, enabled, confirmed)| {
                    let mut v = json!({
                        "slug": slug, "approved": approved, "enabled": enabled, "confirmed": approved && confirmed,
                    });
                    if only.is_some() {
                        v["body"] = match veil.hides(&json!(body)) {
                            true => json!({ "withheld": true }),
                            false => json!(body),
                        };
                    }
                    v
                })
                .collect();
            return Ok(answer(&json!({ "skills": list })));
        }
    };
    let admin = grantor.role == "owner" || grantor.role == "admin";
    let sql = agents_sql();
    let rows: Vec<AgentRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(&grantor.id)
        .bind(admin)
        .bind(only)
        .fetch_all(&mut *tx)
        .await?;
    let detail = match only {
        Some(agent) if !rows.is_empty() => Some((
            setting_pool::chain_json(&mut tx, agent, &grantor.id).await?,
            setting_pool::offers(&mut tx, &grantor.id).await?,
        )),
        _ => None,
    };
    tx.rollback().await?;
    if only.is_some() && rows.is_empty() {
        return Ok(err("not_found", "no such agent"));
    }
    let show = |v: Value| match veil.hides(&v) {
        true => json!({ "withheld": true }),
        false => v,
    };
    let each = |v: Vec<Value>| Value::from(v.into_iter().map(show).collect::<Vec<_>>());
    let mut agents: Vec<Value> = rows
        .into_iter()
        .map(|(id, handle, name, model, instructions, channels)| {
            let mut v = json!({
                "agentId": id, "handle": show(json!(handle)), "displayName": show(json!(name)),
                "model": show(json!(model)), "channels": channels,
            });
            if only.is_some() {
                v["instructions"] = show(json!(instructions));
            }
            v
        })
        .collect();
    let Some((pool, lines)) = detail else {
        return Ok(answer(&json!({ "agents": agents })));
    };
    if let (Some(a), Value::Array(pool)) = (agents.first_mut(), pool) {
        a["pool"] = each(pool);
    }
    Ok(answer(&json!({ "agents": agents, "lines": each(lines) })))
}

/// 두 도구의 답. `operator`·`cause` 는 오퍼레이터를 거친 요청의 것만 넘긴다. `None` 은 DB 오류다.
pub async fn handle(
    st: &PostState,
    guard: Option<Arc<LeakGuard>>,
    me: &Account,
    tool: &str,
    args: &Value,
    operator: Option<&str>,
    cause: Option<&str>,
) -> Option<String> {
    if !on() {
        return Some(refused(&Refused {
            at: None,
            code: "setting_change_off",
            why: None,
            card: None,
        }));
    }
    let (Some(operator), Some(cause), "agent") = (operator, cause, me.kind.as_str()) else {
        return Some(refused(&Refused {
            at: None,
            code: "no_live_turn",
            why: None,
            card: None,
        }));
    };
    let who = Caller {
        me: me.clone(),
        operator: operator.to_owned(),
        cause: cause.to_owned(),
    };
    let out = if tool == GET {
        let o = args.as_object();
        let id = |k: &str| match o.and_then(|o| o.get(k)) {
            None => Ok(None),
            Some(Value::String(s)) if is_zod_uuid(s) => Ok(Some(s.as_str())),
            Some(_) => Err(err("bad_request", &format!("{k} must be an id"))),
        };
        let (agent, automation) = match (id("agentId"), id("automationId")) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => return Some(e),
        };
        let flag = |k: &str| match o.and_then(|o| o.get(k)) {
            None => Ok(false),
            Some(Value::Bool(b)) => Ok(*b),
            Some(_) => Err(err("bad_request", &format!("{k} must be true or false"))),
        };
        let (listed, skills) = match (flag("automations"), flag("skills")) {
            (Ok(a), Ok(b)) => (a, b),
            (Err(e), _) | (_, Err(e)) => return Some(e),
        };
        let slug = match o.and_then(|o| o.get("skillSlug")) {
            None => None,
            Some(Value::String(s)) => Some(s.as_str()),
            Some(_) => return Some(err("bad_request", "skillSlug must be text")),
        };
        let known = [
            "agentId",
            "automations",
            "automationId",
            "skills",
            "skillSlug",
        ];
        if o.is_none_or(|o| o.keys().any(|k| !known.contains(&k.as_str()))) {
            return Some(err(
                "bad_request",
                "only agentId, automations, automationId, skills and skillSlug are taken",
            ));
        }
        let asked = [
            agent.is_some(),
            listed || automation.is_some(),
            skills || slug.is_some(),
        ];
        if asked.iter().filter(|a| **a).count() > 1 {
            return Some(err(
                "bad_request",
                "ask for agents, automations or skills, one at a time",
            ));
        }
        let what = match (agent, automation) {
            _ if asked[2] => What::Skills(slug),
            (None, None) if listed => What::Automations(None),
            (_, Some(a)) => What::Automations(Some(a)),
            (a, None) => What::Agents(a),
        };
        read(st, guard.as_deref(), &who, what).await
    } else {
        let asks = match parse(args) {
            Ok(a) => a,
            Err(m) => return Some(err("bad_request", &m)),
        };
        apply(st, guard, who, asks).await.map(|r| match r {
            Ok(d) => done(&d),
            Err(r) => refused(&r),
        })
    };
    out.inspect_err(|e| eprintln!("core: {tool} failed ({})", crate::db_trace::kind(e)))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_tools_are_added() {
        let base = super::super::lifecycle::tools_list(Some(true)).unwrap();
        let mut with: Value = serde_json::from_str(with_tools(base)).unwrap();
        let tools = with["tools"].as_array_mut().unwrap();
        assert_eq!(tools.remove(0)["name"], GET);
        assert_eq!(tools.remove(0)["name"], CHANGE);
        assert_eq!(with, serde_json::from_str::<Value>(base).unwrap());
        assert_eq!(tools_list(Some(base)), Some(base));
    }
}
