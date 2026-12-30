//! MCP `turn.credential` — 에이전트가 **자기** 다음 턴(이 스레드)이 쓸 연결을 한 번 지정한다([`crate::core::run_pick`]).
//!
//! - 인자: `threadRootId`(uuid) · `credentialId`(uuid = 지정, null = 거두기, 없으면 읽기) · `required`(꼭 이 연결로, 지정할 때만).
//! - 다른 에이전트의 턴은 지정할 수 없다 — 대상 칸이 없다. 선호 종류는 읽히기만 하고 여기서 바꿀 수 없다.
//! - 스위치 `HARKROOM_RUN_PICK` 이 켜졌을 때만 목록에 실린다. 꺼져 있을 때 부르면 `run_pick_off` 다.
//! - 사람이 이 스레드의 연결을 골라 두었으면 지정하지 않는다(`thread_pinned`) — 그 연결이 먼저라 지정해도 쓰이지 않는다.
//! - 지정과 거두기는 이 턴이 불린 스레드에서만 된다(`other_thread`). 주인이 시킨 턴의 지정은 주인이 시킨 턴만 바꾼다(`owner_pick`).
//! - 답에는 연결의 id·이름·종류만 싣는다. 주소·비밀·풀 이름·기기는 싣지 않는다.
use super::respond::text_result;
use super::tools::err;
use crate::auth::Account;
use crate::core::run_pick::{self, Kind, TurnPick};
use crate::core::{principal_read, thread_credential};
use crate::write::{AuditEntry, record_audit};
use serde_json::{Value, json};
use sqlx::PgPool;

pub const NAME: &str = "turn.credential";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ask {
    Read,
    Clear,
    Set { credential: String, required: bool },
}

fn parse(args: &Value) -> Result<(String, Ask), &'static str> {
    let o = args.as_object().ok_or("arguments must be an object")?;
    if o.keys()
        .any(|k| !["threadRootId", "credentialId", "required"].contains(&k.as_str()))
    {
        return Err("only threadRootId, credentialId and required are accepted");
    }
    let uuid = |v: &Value| {
        v.as_str()
            .filter(|s| crate::lists::is_zod_uuid(s))
            .map(str::to_owned)
    };
    let root = o
        .get("threadRootId")
        .and_then(uuid)
        .ok_or("threadRootId must be a uuid")?;
    let required = match o.get("required") {
        None => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("required must be a boolean"),
    };
    let ask = match (o.get("credentialId"), required) {
        (None, None) => Ask::Read,
        (Some(Value::Null), None) => Ask::Clear,
        (None | Some(Value::Null), Some(_)) => return Err("required needs credentialId"),
        (Some(v), r) => Ask::Set {
            credential: uuid(v).ok_or("credentialId must be a uuid or null")?,
            required: r.unwrap_or(false),
        },
    };
    Ok((root, ask))
}

fn schema() -> String {
    let id = |d: &str| json!({ "type": "string", "format": "uuid", "description": d });
    json!({
        "name": NAME,
        "description": "이 스레드에서 **네 다음 턴 하나**가 쓸 연결(구독·API 키)을 지정한다. credentialId 를 빼면 읽기 — 고를 수 있는 연결(options)·지금 지정(next)·사람이 정한 선호 종류(preference)를 준다. credentialId 를 주면 지정, null 이면 거두기. 지금 도는 턴은 바뀌지 않는다: 이어서 바로 돌려면 지정한 뒤 turn.wake 를 건다. 한 번 쓰면 사라지고, 7일 안에 쓰이지 않아도 사라진다(required 도 같다). required: true 는 「꼭 이 연결로」 — 못 쓰면 턴이 시작하지 않고 까닭이 스레드에 선다. 없으면 못 쓸 때 다른 연결로 넘기고 한 줄이 남는다. 일에 특정 연결이 꼭 필요할 때만 쓴다. 다른 에이전트의 턴은 지정할 수 없다 — 맡길 때 필요한 연결을 글에 적으면 받은 에이전트가 스스로 지정한다",
        "inputSchema": {
            "type": "object",
            "properties": {
                "threadRootId": id("이 스레드의 뿌리 글"),
                "credentialId": { "type": ["string", "null"], "format": "uuid", "description": "options 의 id. null 이면 지정을 거둔다" },
                "required": { "type": "boolean", "description": "꼭 이 연결로(기본 false)" },
            },
            "required": ["threadRootId"],
            "additionalProperties": false,
        },
        "execution": { "taskSupport": "forbidden" },
    })
    .to_string()
}

/// `tools/list` 의 글자 — 이 에이전트에게 켜져 있으면 도구를 더한 것, 아니면 받은 그대로.
pub fn tools_list(list: Option<&'static str>, agent: &str) -> Option<&'static str> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    // 받는 목록은 프로세스에 몇 벌뿐이다 — 한 벌에 한 번만 짓는다.
    static MADE: Mutex<Option<HashMap<usize, &'static str>>> = Mutex::new(None);
    if !run_pick::on(agent) {
        return list;
    }
    let list = list?;
    let mut made = MADE.lock().unwrap_or_else(|p| p.into_inner());
    Some(
        made.get_or_insert_default()
            .entry(list.as_ptr() as usize)
            .or_insert_with(|| with_tool(list)),
    )
}

fn with_tool(list: &'static str) -> &'static str {
    match list.split_once("\"tools\":[") {
        Some((head, tail)) => {
            Box::leak(format!("{head}\"tools\":[{},{tail}", schema()).into_boxed_str())
        }
        None => list,
    }
}

pub async fn answer(
    read: &PgPool,
    w: &PgPool,
    me: &Account,
    args: &Value,
    cause: Option<&str>,
) -> Option<String> {
    if me.kind != "agent" {
        return Some(err(
            "agents_only",
            "an agent picks the connection of its own next turn; people pick it on the thread",
        ));
    }
    if !run_pick::on(&me.id) {
        return Some(err(
            "run_pick_off",
            "picking a connection for a turn is off",
        ));
    }
    let (root, ask) = match parse(args) {
        Ok(p) => p,
        Err(m) => return Some(err("invalid_request", m)),
    };
    if let Err(t) = super::plan_write::gate(read, me, &root).await? {
        return Some(t);
    }
    Some(run(w, me, &root, ask, cause).await.unwrap_or_else(|e| {
        eprintln!("turn.credential failed ({})", crate::db_trace::kind(&e));
        err(
            "internal",
            "the connection of the next turn was not changed",
        )
    }))
}

async fn run(
    w: &PgPool,
    me: &Account,
    root: &str,
    ask: Ask,
    cause: Option<&str>,
) -> sqlx::Result<String> {
    if ask != Ask::Read && !called_here(w, root, cause).await? {
        return Ok(err(
            "other_thread",
            "only a turn that was called in this thread can change the connection of its next turn",
        ));
    }
    let owned = || {
        err(
            "owner_pick",
            "the connection of the next turn was picked in a turn the agent's owner asked for; only such a turn can change it",
        )
    };
    match ask {
        Ask::Read => {}
        Ask::Clear => {
            let by_owner = asked_by_owner(w, &me.id, cause).await?;
            if run_pick::clear_turn(w, &me.id, root, by_owner).await? {
                note(w, me, root, json!({ "credentialId": null })).await;
            } else if run_pick::next_turn(w, &me.id, root).await?.is_some() {
                return Ok(owned());
            }
        }
        Ask::Set {
            credential,
            required,
        } => {
            let by_owner = asked_by_owner(w, &me.id, cause).await?;
            if let Some((code, m)) = refused(w, &me.id, root, &credential, by_owner).await? {
                return Ok(err(code, m));
            }
            if !run_pick::set_turn(w, &me.id, root, &credential, required, cause, by_owner).await? {
                return Ok(owned());
            }
            let detail = json!({ "credentialId": credential, "required": required });
            note(w, me, root, detail).await;
        }
    }
    let options = thread_credential::options(w, &me.id).await?;
    let next = run_pick::next_turn(w, &me.id, root).await?;
    let mut c = w.acquire().await?;
    let kind = run_pick::load_kind(&mut c, &me.id).await?;
    Ok(text_result(
        &view(&options, next.as_ref(), kind).to_string(),
    ))
}

/// 이 턴을 띄운 글이 이 스레드에 있나. 띄운 글을 모르면 아니다.
async fn called_here(w: &PgPool, root: &str, cause: Option<&str>) -> sqlx::Result<bool> {
    match cause {
        Some(c) => run_pick::in_thread(w, c, root).await,
        None => Ok(false),
    }
}

async fn asked_by_owner(w: &PgPool, agent: &str, cause: Option<&str>) -> sqlx::Result<bool> {
    Ok(principal_read::asker(w, agent, cause).await? == principal_read::Asker::Owner)
}

/// 지정할 수 없는 까닭. 첫 단계 밖의 줄은 이 턴을 시킨 사람이 에이전트의 주인일 때만 된다 — 시킨 사람을 모르면 안 된다.
async fn refused(
    w: &PgPool,
    agent: &str,
    root: &str,
    credential: &str,
    by_owner: bool,
) -> sqlx::Result<Option<(&'static str, &'static str)>> {
    if super::msg_post::pinned_credential(w, root, agent)
        .await
        .is_some()
    {
        return Ok(Some((
            "thread_pinned",
            "a person picked the connection of this thread, and that pick comes first",
        )));
    }
    let owner = if by_owner {
        crate::core::owner_memory::owner(w, agent).await
    } else {
        None
    };
    let me = owner.as_deref().unwrap_or_default();
    Ok(
        match thread_credential::pick_refused(w, agent, credential, me).await? {
            Some(("credential_tier_owner_only", _)) => Some((
                "credential_tier_owner_only",
                "a connection past the first step can be picked only in a turn the agent's owner asked for",
            )),
            Some((code, _)) => Some((
                code,
                "not a connection this agent may use; call without credentialId to see the options",
            )),
            None => None,
        },
    )
}

fn view(
    options: &[thread_credential::CredentialOption],
    next: Option<&TurnPick>,
    kind: Option<Kind>,
) -> Value {
    let list: Vec<Value> = options
        .iter()
        .map(|(id, name, line, _, _)| {
            json!({ "id": id, "name": name, "kind": Kind::of_line(Some(line)).map(Kind::tag) })
        })
        .collect();
    json!({
        "options": list,
        "next": next.map(|p| json!({ "credentialId": p.credential_id, "required": p.required })),
        "preference": kind.map(Kind::tag),
    })
}

async fn note(w: &PgPool, me: &Account, root: &str, detail: Value) {
    record_audit(
        w,
        AuditEntry {
            action: "turn.credential.set",
            actor_id: Some(&me.id),
            actor_handle: Some(&me.handle),
            target: Some(root),
            ip: None,
            detail,
        },
    )
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: &str = "11111111-1111-4111-8111-111111111111";
    const C: &str = "22222222-2222-4222-8222-222222222222";

    #[test]
    fn arguments_name_only_this_thread_and_a_line() {
        let ok = |v: Value| parse(&v).map(|p| p.1);
        assert_eq!(ok(json!({ "threadRootId": R })), Ok(Ask::Read));
        assert_eq!(
            ok(json!({ "threadRootId": R, "credentialId": null })),
            Ok(Ask::Clear)
        );
        for (required, want) in [(None, false), (Some(true), true)] {
            let mut v = json!({ "threadRootId": R, "credentialId": C });
            if let Some(r) = required {
                v["required"] = json!(r);
            }
            assert_eq!(
                ok(v),
                Ok(Ask::Set {
                    credential: C.into(),
                    required: want
                })
            );
        }
        for bad in [
            json!([]),
            json!({}),
            json!({ "threadRootId": "x" }),
            json!({ "threadRootId": R, "credentialId": "x" }),
            json!({ "threadRootId": R, "required": true }),
            json!({ "threadRootId": R, "credentialId": null, "required": true }),
            json!({ "threadRootId": R, "credentialId": C, "required": "yes" }),
            // 다른 에이전트를 가리키는 칸은 없다.
            json!({ "threadRootId": R, "credentialId": C, "agentId": C }),
        ] {
            assert!(parse(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn listed_only_when_on_and_the_list_stays_json() {
        assert_eq!(tools_list(Some("x"), R), Some("x"));
        let v: Value = serde_json::from_str(with_tool("{\"tools\":[{\"name\":\"a\"}]}")).unwrap();
        assert_eq!(v["tools"][0]["name"], NAME);
        assert_eq!(v["tools"][1]["name"], "a");
    }
}
