//! 에이전트가 청한 설정 변경을 적용한다 — 만들기, 이름·지시문·모델 고치기, 쓰는 차례(풀) 바꾸기, 채널에 넣기·빼기.
//!
//! - 한 번의 부름은 **한 트랜잭션**이다: 판정([`super::setting_judge::judge`]) → 쓰기 → 기록([`super::setting_change::record`]) → 스레드 한 줄.
//!   하나라도 카드·거절·실패면 앞의 변경과 기록과 글이 모두 되돌아간다. 그래서 글을 세우는 트랜잭션의 훅([`BeforeCommit`]) 안에서 한다.
//! - 하나라도 카드로 가야 하면 부름 전체가 승인 카드 한 장이 된다([`super::setting_card`]). 카드를 세울 때도, 승인한 뒤에도 같은
//!   [`Job`] 이 돈다: 세울 때는 저장점 안에서 돌려 보고 되돌려([`Mode::Preview`]) 앞뒤 값을 얻고, 승인하면 처음부터 다시 돌린다([`Mode::Approved`]).
//! - 기록과 스레드 줄에는 가린 값만 쓴다([`Veil`]). 줄의 이름도 기록을 거르는 것과 같은 판정을 지난다.
//! - 커밋한 뒤의 일(비밀 허락의 다시 승인 알림, 채널 들고남 알림)은 요청이 끊겨도 끝까지 간다.
use super::account_side;
use super::agent_create::{Created, Edited, check_body, check_patch, create_in, edit_in};
use super::audience::audience_for;
use super::channel_members::{set_member, tell_added, tell_dropped};
use super::leak_guard::LeakGuard;
use super::mcp::automation_propose::{parse_patch, parse_rest};
use super::msg_post::{
    BeforeCommit, BeforeCommitFuture, Origin, Outcome, PostBody, PostState, Rejection,
    channel_is_dm, post_in_tx,
};
use super::setting_change::{Change, Field, How, Kind, RecordError, Recorded, Veil, record};
use super::setting_judge::{
    Action, Basis, CardWhy, DenyWhy, Turn, Verdict, approved, ground, judge, place,
};
use super::shared_instructions::audit_in;
use super::{
    agent_delete, exec_credential, exec_credential_push, exec_key_remove, grant_keep, grant_pause,
    setting_card, setting_pool, setting_skill,
};
use crate::auth::Account;
use crate::lists::is_zod_uuid;
use crate::write::AuditEntry;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;
use std::sync::{Arc, Mutex};

/// 한 번에 바꾸는 수.
pub const MAX_CHANGES: usize = 20;
/// 새 에이전트를 만들며 넣는 채널 수.
const MAX_CHANNELS: usize = 20;
/// 번역 표지의 글자 인자 상한(앱의 표와 같다).
const MAX_NAMES: usize = 200;

/// 이 모듈이 지정·판정·기록([`super::setting_delegate::PRIVILEGES`])과 에이전트 만들기·고치기, 채널 멤버, 글 올리기 권한에 더해 쓰는 것.
pub const PRIVILEGES: &[(&str, &str)] = &[
    ("message.body", "UPDATE"),
    ("message.meta", "UPDATE"),
    ("agent_exec_credential", "SELECT"),
    ("exec_credential", "SELECT"),
    ("secret", "SELECT"),
    ("secret_version", "SELECT"),
];

#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    Create {
        body: Map<String, Value>,
        channels: Vec<String>,
    },
    Update {
        agent: String,
        body: Map<String, Value>,
    },
    Join {
        agent: String,
        channel: String,
    },
    Leave {
        agent: String,
        channel: String,
    },
    /// 쓰는 차례를 통째로. `tiers` 는 같은 자리 줄의 묶음 번호(1 부터).
    Pool {
        agent: String,
        ids: Vec<String>,
        tiers: Vec<i16>,
    },
    /// 언제나 카드로 간다. 한 부름에 이것 하나만.
    Delete {
        agent: String,
    },
    /// 자동화 — `body` 는 앱의 만들기·고치기와 같은 칸이다.
    AutomationCreate {
        body: Map<String, Value>,
    },
    AutomationUpdate {
        id: String,
        body: Map<String, Value>,
    },
    /// 언제나 카드로 간다. 한 부름에 이것 하나만.
    AutomationDelete {
        id: String,
    },
    SkillCreate {
        slug: String,
        body: String,
    },
    SkillUpdate {
        slug: String,
        body: Option<String>,
        enabled: Option<bool>,
    },
    /// 언제나 카드로 간다. 한 부름에 이것 하나만.
    SkillDelete {
        slug: String,
    },
}

impl Ask {
    /// 도구 인자의 꼴 — [`parse`] 가 다시 읽는다.
    pub(super) fn to_json(&self) -> Value {
        let with = |op: &str, body: &Map<String, Value>| {
            let mut v = Value::Object(body.clone());
            v["op"] = json!(op);
            v
        };
        match self {
            Ask::Create { body, channels } => {
                let mut v = with("create", body);
                v["channels"] = json!(channels);
                v
            }
            Ask::Update { agent, body } => {
                let mut v = with("update", body);
                v["agentId"] = json!(agent);
                v
            }
            Ask::Join { agent, channel } => {
                json!({ "op": "join", "agentId": agent, "channelId": channel })
            }
            Ask::Leave { agent, channel } => {
                json!({ "op": "leave", "agentId": agent, "channelId": channel })
            }
            Ask::Pool { agent, ids, tiers } => {
                let mut groups: Vec<Vec<&String>> = Vec::new();
                for (i, id) in ids.iter().enumerate() {
                    match groups.last_mut() {
                        Some(g) if tiers[i] == tiers[i - 1] => g.push(id),
                        _ => groups.push(vec![id]),
                    }
                }
                json!({ "op": "pool", "agentId": agent, "groups": groups })
            }
            Ask::Delete { agent } => json!({ "op": "delete", "agentId": agent }),
            Ask::AutomationCreate { body } => with("automation.create", body),
            Ask::AutomationUpdate { id, body } => {
                let mut v = with("automation.update", body);
                v["automationId"] = json!(id);
                v
            }
            Ask::AutomationDelete { id } => {
                json!({ "op": "automation.delete", "automationId": id })
            }
            Ask::SkillCreate { slug, body } => {
                json!({ "op": "skill.create", "slug": slug, "body": body })
            }
            Ask::SkillUpdate {
                slug,
                body,
                enabled,
            } => {
                let mut v = json!({ "op": "skill.update", "slug": slug });
                if let Some(b) = body {
                    v["body"] = json!(b);
                }
                if let Some(e) = enabled {
                    v["enabled"] = json!(e);
                }
                v
            }
            Ask::SkillDelete { slug } => json!({ "op": "skill.delete", "slug": slug }),
        }
    }
}

/// `changes` 의 한 칸. 적힌 칸 말고는 받지 않는다 — 모르는 칸을 버리면 부른 쪽은 바뀐 줄 안다.
fn one(v: &Value) -> Result<Ask, String> {
    let o = v.as_object().ok_or("each change must be an object")?;
    let op = o.get("op").and_then(Value::as_str).unwrap_or_default();
    let open: &[&str] = match op {
        "create" => &["handle", "displayName", "instructions", "model", "channels"],
        "update" => &["agentId", "handle", "displayName", "instructions", "model"],
        "join" | "leave" => &["agentId", "channelId"],
        "pool" => &["agentId", "groups"],
        "delete" => &["agentId"],
        "automation.create" => &["name", "body", "channelId", "trigger", "debounceSec"],
        "automation.update" => &[
            "automationId",
            "name",
            "body",
            "channelId",
            "trigger",
            "debounceSec",
            "enabled",
        ],
        "automation.delete" => &["automationId"],
        "skill.create" => &["slug", "body"],
        "skill.update" => &["slug", "body", "enabled"],
        "skill.delete" => &["slug"],
        _ => {
            return Err("op must be create, update, join, leave, pool, delete, automation.create, automation.update, automation.delete, skill.create, skill.update or skill.delete".into());
        }
    };
    if let Some(k) = o.keys().find(|k| *k != "op" && !open.contains(&k.as_str())) {
        // 모르는 칸 이름은 부른 쪽의 글자다 — 길면 자른다.
        let k: String = k.chars().take(40).collect();
        return Err(format!("{op} does not take the field {k}"));
    }
    let id = |k: &str| match o.get(k).and_then(Value::as_str) {
        Some(s) if is_zod_uuid(s) => Ok(s.to_lowercase()),
        _ => Err(format!("{k} must be an id")),
    };
    let slug = || match o.get("slug").and_then(Value::as_str) {
        Some(s) if setting_skill::slug_ok(s) => Ok(s.to_owned()),
        _ => Err("slug must be 2 to 40 lowercase letters, digits or hyphens".to_owned()),
    };
    let text = || match o.get("body") {
        None => Ok(None),
        Some(Value::String(s)) if setting_skill::body_ok(s) => Ok(Some(s.clone())),
        Some(_) => Err(format!(
            "body must be 1 to {} characters",
            super::msg_edit::MAX_MESSAGE_BODY_CHARS
        )),
    };
    let body: Map<String, Value> = o
        .iter()
        .filter(|(k, _)| !matches!(k.as_str(), "op" | "agentId" | "channels" | "automationId"))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Ok(match op {
        "create" => {
            check_body(&body).map_err(|_| "create needs a valid handle and displayName; instructions up to 8000 characters, model up to 64".to_owned())?;
            let mut channels = Vec::new();
            for c in match o.get("channels") {
                None => &[][..],
                Some(Value::Array(a)) if a.len() <= MAX_CHANNELS => a,
                _ => return Err(format!("channels must be up to {MAX_CHANNELS} ids")),
            } {
                let c = c.as_str().filter(|s| is_zod_uuid(s));
                let c = c.ok_or("channels must be channel ids")?.to_lowercase();
                if !channels.contains(&c) {
                    channels.push(c);
                }
            }
            Ask::Create { body, channels }
        }
        "update" => {
            let agent = id("agentId")?;
            check_patch(&body).map_err(|f| format!("{f} is not valid"))?;
            if body.is_empty() {
                return Err("update needs at least one field to change".into());
            }
            Ask::Update { agent, body }
        }
        "join" => Ask::Join {
            agent: id("agentId")?,
            channel: id("channelId")?,
        },
        "leave" => Ask::Leave {
            agent: id("agentId")?,
            channel: id("channelId")?,
        },
        "pool" => {
            let groups = json!({ "groups": o.get("groups") });
            let (ids, tiers) = exec_credential::parse_groups(&groups).map_err(|_| {
                "groups must be lists of distinct line ids, in the order to use them".to_owned()
            })?;
            Ask::Pool {
                agent: id("agentId")?,
                ids,
                tiers,
            }
        }
        "automation.create" => {
            parse_rest(&Value::Object(body.clone()))
                .ok_or("automation.create needs a name, a body, a channelId and a valid trigger")?;
            Ask::AutomationCreate { body }
        }
        "automation.update" => {
            let id = id("automationId")?;
            if body.is_empty() {
                return Err("automation.update needs at least one field to change".into());
            }
            parse_patch(&Value::Object(body.clone()))
                .ok_or("a field of automation.update is not valid")?;
            Ask::AutomationUpdate { id, body }
        }
        "automation.delete" => Ask::AutomationDelete {
            id: id("automationId")?,
        },
        "skill.create" => Ask::SkillCreate {
            slug: slug()?,
            body: text()?.ok_or("skill.create needs a body")?,
        },
        "skill.update" => {
            let enabled = match o.get("enabled") {
                None => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => return Err("enabled must be true or false".into()),
            };
            let (slug, body) = (slug()?, text()?);
            if body.is_none() && enabled.is_none() {
                return Err("skill.update needs body or enabled".into());
            }
            Ask::SkillUpdate {
                slug,
                body,
                enabled,
            }
        }
        "skill.delete" => Ask::SkillDelete { slug: slug()? },
        _ => Ask::Delete {
            agent: id("agentId")?,
        },
    })
}

/// 도구 인자 `{ changes: [...] }`.
pub fn parse(args: &Value) -> Result<Vec<Ask>, String> {
    let o = args.as_object().ok_or("arguments must be an object")?;
    if o.keys().any(|k| k != "changes") {
        return Err("only changes is taken".into());
    }
    let asks: Vec<Ask> = match o.get("changes").and_then(Value::as_array) {
        Some(a) if (1..=MAX_CHANGES).contains(&a.len()) => {
            a.iter().map(one).collect::<Result<_, _>>()?
        }
        _ => return Err(format!("changes must hold 1 to {MAX_CHANGES} items")),
    };
    let deletes = |a: &Ask| {
        matches!(
            a,
            Ask::Delete { .. } | Ask::AutomationDelete { .. } | Ask::SkillDelete { .. }
        )
    };
    if asks.len() > 1 && asks.iter().any(deletes) {
        return Err("delete must be the only change in the call".into());
    }
    Ok(asks)
}

/// 되돌린 까닭. `at` 은 걸린 변경의 자리.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub at: Option<usize>,
    pub code: &'static str,
    pub why: Option<&'static str>,
    /// 승인을 기다리는 카드.
    pub card: Option<String>,
}

impl Refused {
    pub fn new(code: &'static str) -> Self {
        Refused {
            at: None,
            code,
            why: None,
            card: None,
        }
    }
}

#[derive(Debug)]
pub(super) enum Stop {
    No(Refused),
    Db(sqlx::Error),
}

impl From<sqlx::Error> for Stop {
    fn from(e: sqlx::Error) -> Self {
        Stop::Db(e)
    }
}

pub(super) fn no(code: &'static str) -> Stop {
    Stop::No(Refused::new(code))
}

/// 적용한 변경 하나. `fields` 는 기록에 적힌, 가린 값이다.
#[derive(Debug, Clone)]
pub struct Applied {
    pub id: String,
    pub action: &'static str,
    pub kind: Kind,
    /// 에이전트나 자동화의 id, 스킬의 이름.
    pub target: String,
    pub fields: Value,
}

/// 비밀 허락이 멈춘 에이전트.
#[derive(Debug, Clone)]
pub(super) struct Paused {
    pub(super) fields: Vec<&'static str>,
    pub(super) stopped: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Done {
    pub batch: String,
    pub applied: Vec<Applied>,
    /// 이번에 멈춘 비밀 허락 수.
    pub paused: u64,
    pub(super) pauses: Vec<Paused>,
    /// 쓰는 차례에 새 하네스가 들어 멈춘 비밀 허락.
    pub(super) line_stops: Vec<String>,
    /// 쓰는 차례에 넣거나 뺀 (에이전트, 줄).
    pub(super) lines: Vec<(String, String)>,
    /// 채널·에이전트·넣었나.
    pub(super) moves: Vec<(String, String, bool)>,
    /// 지우면 함께 사라지는 것(카드에 보일 것).
    pub(super) losses: Option<Value>,
    /// 끝난 자동화 위임장 — 커밋한 뒤 그 카드를 고친다.
    pub(super) ended: Vec<String>,
    /// 지운 에이전트 — 커밋한 뒤 거둘 것.
    pub(super) removed: Option<(String, Arc<agent_delete::Removed>)>,
}

/// 부른 턴 — 오퍼레이터가 붙인 값이다.
#[derive(Debug, Clone)]
pub struct Caller {
    pub me: Account,
    pub operator: String,
    pub cause: String,
}

impl Caller {
    pub fn turn(&self) -> Turn<'_> {
        Turn {
            agent: &self.me.id,
            operator: &self.operator,
            cause: &self.cause,
        }
    }
}

/// 어떻게 돌리나.
#[derive(Debug, Clone)]
pub(super) enum Mode {
    /// 바로 적용 — 카드로 갈 변경을 만나면 멈춘다.
    Direct,
    /// 카드에 보일 앞뒤 값을 얻으려 돌려 본다. 부르는 쪽이 저장점으로 되돌린다.
    Preview,
    /// 이 근거로 세운 카드를 이 사람(`Basis::granted_by`)이 승인했다.
    Approved(Basis),
}

pub(super) struct Job<'a> {
    who: &'a Caller,
    pub(super) veil: Veil,
    batch: String,
    pub(super) done: Done,
    /// 줄에 적을 이름(가린 것).
    names: Vec<String>,
    pub(super) mode: Mode,
    /// 마지막 판정의 근거.
    pub(super) basis: Option<Basis>,
    /// 카드로 간 까닭들(겹치지 않게).
    pub(super) whys: Vec<CardWhy>,
    /// 판정과 바뀐 칸의 앞뒤 원래 값 — 해시로만 쓴다. 새로 만든 에이전트의 id 는 돌 때마다 달라 `new` 로 적는다.
    pub(super) seen: Vec<Value>,
    pub(super) made: Vec<String>,
    /// 카드에 보일 변경들. 가린 값만 싣는다.
    pub(super) shown: Vec<Value>,
    /// 새 값이나 대상 이름을 가려야 한다 — 승인하는 사람이 무엇을 정하는지 볼 수 없으므로 카드를 세우지 않는다.
    pub(super) hidden: bool,
    /// 다음 감사 줄에 함께 적을 것.
    pub(super) extra: Map<String, Value>,
}

impl<'a> Job<'a> {
    /// 변경 전부를 돌린다. 하나라도 걸리면 부르는 쪽이 트랜잭션(또는 저장점)을 되돌린다.
    pub(super) async fn run(
        conn: &mut PgConnection,
        who: &'a Caller,
        guard: Option<&LeakGuard>,
        mode: Mode,
        asks: &[Ask],
    ) -> Result<Self, Stop> {
        let batch: String = sqlx::query_scalar("select gen_random_uuid()::text")
            .fetch_one(&mut *conn)
            .await?;
        let mut job = Job {
            who,
            veil: Veil::load(conn, guard).await?,
            done: Done {
                batch: batch.clone(),
                ..Done::default()
            },
            batch,
            names: Vec::new(),
            mode,
            basis: None,
            whys: Vec::new(),
            seen: Vec::new(),
            made: Vec::new(),
            shown: Vec::new(),
            hidden: false,
            extra: Map::new(),
        };
        for (i, ask) in asks.iter().enumerate() {
            job.one(conn, ask).await.map_err(|s| match s {
                Stop::No(r) => Stop::No(Refused { at: Some(i), ..r }),
                // 이름을 두고 동시에 다툰 경우.
                Stop::Db(e)
                    if e.as_database_error()
                        .is_some_and(|d| d.is_unique_violation()) =>
                {
                    Stop::No(Refused {
                        at: Some(i),
                        ..Refused::new("handle_taken")
                    })
                }
                db => db,
            })?;
        }
        if job.done.applied.is_empty() {
            return Err(no("no_change"));
        }
        Ok(job)
    }

    /// 바꾸기 전 값·바꿀 값·변경 자체가 카드감인 까닭의 해시.
    pub(super) fn digest(&self) -> String {
        super::merge_approval_peek::sha256_hex(&Value::from(self.seen.clone()).to_string())
    }

    /// 글을 이 묶음의 스레드 줄로 쓴다.
    pub(super) async fn write_line(
        &self,
        conn: &mut PgConnection,
        message: &str,
    ) -> sqlx::Result<()> {
        let n = self.done.applied.len();
        let applied = &self.done.applied;
        let deleted = applied
            .iter()
            .find(|a| a.action.ends_with(".deleted"))
            .map(|a| a.kind);
        let (body, meta) = line(&self.who.me.id, &self.batch, n, &self.names, deleted);
        sqlx::query("update message set body = $2, meta = meta || $3::jsonb where id = $1::uuid")
            .bind(message)
            .bind(body)
            .bind(meta.to_string())
            .execute(conn)
            .await?;
        Ok(())
    }

    /// 지정한 사람 — 판정([`Self::may`])에 넣을 값을 먼저 구할 때 쓴다. 지정 줄이 잠겨 판정까지 같은 사람이다.
    async fn person(&self, conn: &mut PgConnection) -> Result<String, Stop> {
        match &self.mode {
            Mode::Approved(b) => Ok(b.granted_by.clone()),
            _ => match ground(conn, &self.who.turn()).await? {
                Ok(b) => Ok(b.granted_by),
                Err(d) => Err(no(d.code())),
            },
        }
    }

    pub(super) async fn may(
        &mut self,
        conn: &mut PgConnection,
        action: Action<'_>,
    ) -> Result<Basis, Stop> {
        let (basis, whys) = match &self.mode {
            Mode::Approved(basis) => match approved(conn, basis, &action).await? {
                Ok(whys) => (basis.clone(), whys),
                Err(d) => return Err(no(d.code())),
            },
            mode => match judge(conn, &self.who.turn(), &action).await? {
                Verdict::Apply(b) => (b, Vec::new()),
                Verdict::Card(b, w) if matches!(mode, Mode::Preview) => (b, w),
                Verdict::Card(_, w) => {
                    return Err(Stop::No(Refused {
                        why: w.first().map(|w| w.code()),
                        ..Refused::new("needs_approval")
                    }));
                }
                Verdict::Deny(d) => return Err(no(d.code())),
            },
        };
        let own: Vec<&str> = whys
            .iter()
            .filter(|w| !w.is_about_turn())
            .map(|w| w.code())
            .collect();
        self.seen.push(json!(["why", own]));
        for w in whys {
            if !self.whys.contains(&w) {
                self.whys.push(w);
            }
        }
        self.basis = Some(basis.clone());
        Ok(basis)
    }

    /// 해시와 카드에 쓸 앞뒤 값을 모은다.
    fn keep(&mut self, action: &str, kind: Kind, id: &str, name: &str, fields: &[Field<'_>]) {
        let new = self.made.iter().any(|m| m == id);
        let target = if new { "new" } else { id };
        let mut out = Map::new();
        for f in fields.iter().filter(|f| f.before != f.after) {
            self.seen
                .push(json!([action, target, f.name, f.before, f.after]));
            self.hidden |= self.veil.hides(&f.after);
            let v = match self.veil.hides(&f.before) {
                true => json!({ "beforeWithheld": true, "after": f.after }),
                false => json!({ "before": f.before, "after": f.after }),
            };
            out.insert(f.name.to_owned(), v);
        }
        if !out.is_empty() {
            let id = (!new).then_some(id);
            let mut shown =
                json!({ "action": action, "agentId": null, "name": name, "fields": out });
            shown[id_key(kind)] = json!(id);
            self.shown.push(shown);
        }
    }

    /// 글과 카드에 적을 이름.
    fn veiled(&self, handle: &str) -> String {
        match self.veil.hides(&json!(handle)) {
            true => "•••".to_owned(),
            false => handle.to_owned(),
        }
    }

    /// 기록한다. 바뀐 것이 없으면 `false`.
    async fn note(
        &mut self,
        conn: &mut PgConnection,
        basis: &Basis,
        action: &'static str,
        agent: &str,
        fields: Vec<Field<'_>>,
    ) -> Result<bool, Stop> {
        // 지운 뒤에는 묘비 이름만 남는다 — 기록하는 칸에 이름이 있으면 그것을 쓴다.
        let gone = fields
            .iter()
            .find(|f| action == "agent.deleted" && f.name == "handle")
            .and_then(|f| f.before.as_str().map(str::to_owned));
        let handle: Option<String> = match gone {
            Some(h) => Some(h),
            None => {
                sqlx::query_scalar("select handle from account where id = $1::uuid")
                    .bind(agent)
                    .fetch_optional(&mut *conn)
                    .await?
            }
        };
        let handle = handle.unwrap_or_default();
        self.write(conn, basis, action, (Kind::Agent, agent, &handle), fields)
            .await
    }

    /// 대상 `(종류, id, 이름)` 에 한 변경을 적는다. 바뀐 것이 없으면 `false`.
    pub(super) async fn write(
        &mut self,
        conn: &mut PgConnection,
        basis: &Basis,
        action: &'static str,
        (kind, target, name): (Kind, &str, &str),
        fields: Vec<Field<'_>>,
    ) -> Result<bool, Stop> {
        self.hidden |= self.veil.hides(&json!(name));
        let name = self.veiled(name);
        self.keep(action, kind, target, &name, &fields);
        let how = match &self.mode {
            Mode::Approved(b) => How::Approved(b, &b.granted_by),
            _ => How::Direct(basis),
        };
        let change = Change {
            batch: &self.batch,
            action,
            kind,
            target,
            fields,
        };
        let Recorded { id, fields } = match record(conn, &self.veil, how, change).await {
            Ok(r) => r,
            Err(RecordError::Empty) => return Ok(false),
            Err(RecordError::Field(_)) => return Err(no("internal")),
            Err(RecordError::Db(e)) => return Err(e.into()),
        };
        // 감사에는 값 없이 어느 칸인지만 — 값은 가려서 적은 변경 기록에 있다.
        let names: Vec<&String> = fields
            .as_object()
            .map(|o| o.keys().collect())
            .unwrap_or_default();
        let mut detail = std::mem::take(&mut self.extra);
        detail.insert("settingChange".into(), json!(id));
        detail.insert("fields".into(), json!(names));
        if let Mode::Approved(b) = &self.mode {
            detail.insert("approvedBy".into(), json!(b.granted_by));
        }
        let entry = AuditEntry {
            action,
            actor_id: Some(&self.who.me.id),
            actor_handle: Some(&self.who.me.handle),
            target: Some(target),
            ip: None,
            detail: Value::Object(detail),
        };
        audit_in(conn, entry).await?;
        self.done.applied.push(Applied {
            id,
            action,
            kind,
            target: target.to_owned(),
            fields,
        });
        if !self.names.contains(&name) {
            self.names.push(name);
        }
        Ok(true)
    }

    async fn moved(
        &mut self,
        conn: &mut PgConnection,
        agent: &str,
        channel: &str,
        add: bool,
    ) -> Result<(), Stop> {
        let (act, action) = match add {
            true => (Action::AgentJoin { agent, channel }, "channel.member.added"),
            false => (
                Action::AgentLeave { agent, channel },
                "channel.member.removed",
            ),
        };
        let basis = self.may(conn, act).await?;
        if !set_member(conn, channel, agent, add).await?.map_err(no)? {
            return Ok(());
        }
        let (gone, there) = (json!([]), json!([channel]));
        let (before, after) = if add { (gone, there) } else { (there, gone) };
        let field = Field {
            name: "channels",
            before,
            after,
        };
        self.note(conn, &basis, action, agent, vec![field]).await?;
        self.done
            .moves
            .push((channel.to_owned(), agent.to_owned(), add));
        Ok(())
    }

    async fn one(&mut self, conn: &mut PgConnection, ask: &Ask) -> Result<(), Stop> {
        match ask {
            Ask::AutomationCreate { body } => self.automation_create(conn, body).await,
            Ask::AutomationUpdate { id, body } => self.automation_update(conn, id, body).await,
            Ask::AutomationDelete { id } => self.automation_delete(conn, id).await,
            Ask::SkillCreate { slug, body } => self.skill_create(conn, slug, body).await,
            Ask::SkillUpdate {
                slug,
                body,
                enabled,
            } => {
                self.skill_update(conn, slug, body.as_deref(), *enabled)
                    .await
            }
            Ask::SkillDelete { slug } => self.skill_delete(conn, slug).await,
            Ask::Join { agent, channel } => self.moved(conn, agent, channel, true).await,
            Ask::Leave { agent, channel } => self.moved(conn, agent, channel, false).await,
            Ask::Delete { agent } => {
                // 카드를 세운 에이전트가 사라지면 그 카드의 답을 받을 곳이 없다.
                if agent.eq_ignore_ascii_case(&self.who.me.id) {
                    return Err(no("cannot_delete_self"));
                }
                let basis = self.may(conn, Action::AgentDelete { agent }).await?;
                if let Mode::Preview = self.mode {
                    let lost = setting_card::losses(conn, &self.veil, agent, &basis.granted_by);
                    let lost = lost.await?;
                    self.done.losses = Some(lost);
                }
                let by = Some(basis.granted_by.as_str());
                let Some(removed) = agent_delete::delete_in(conn, agent, by).await? else {
                    return Err(no("not_found"));
                };
                let fields = vec![
                    Field {
                        name: "deleted",
                        before: json!(false),
                        after: json!(true),
                    },
                    Field {
                        name: "handle",
                        before: json!(removed.handle()),
                        after: Value::Null,
                    },
                ];
                self.extra = removed.detail();
                self.note(conn, &basis, "agent.deleted", agent, fields)
                    .await?;
                self.done.removed = Some((agent.clone(), Arc::new(removed)));
                Ok(())
            }
            Ask::Pool { agent, ids, tiers } => {
                // 판정과 쓰기가 한 트랜잭션이고, 견준 줄은 끝까지 잠긴다 — 그 사이 표시가 바뀌지 않는다.
                let person = self.person(conn).await?;
                let crosses = account_side::crosses(conn, agent, &person, ids).await?;
                let basis = self.may(conn, Action::AgentPool { agent, crosses }).await?;
                let person = &basis.granted_by;
                let before = setting_pool::chain(conn, agent, person).await?;
                let wrote = setting_pool::write(
                    conn,
                    (&self.who.me, false),
                    person,
                    agent,
                    &before,
                    ids,
                    tiers,
                );
                let Some(wrote) = wrote.await?.map_err(no)? else {
                    return Ok(());
                };
                let after = setting_pool::chain(conn, agent, person).await?;
                if !wrote.harnesses.is_empty() {
                    self.extra
                        .insert("harnessesAdded".into(), json!(wrote.harnesses));
                }
                let field = Field {
                    name: "pool",
                    before: before.json,
                    after: after.json,
                };
                self.note(conn, &basis, "agent.updated", agent, vec![field])
                    .await?;
                self.done.paused += wrote.paused;
                self.done.line_stops.extend(wrote.stopped);
                let moved = wrote.moved.into_iter().map(|id| (agent.clone(), id));
                self.done.lines.extend(moved);
                Ok(())
            }
            Ask::Create { body, channels } => {
                let basis = self.may(conn, Action::AgentCreate).await?;
                let id = match create_in(conn, body, &basis.granted_by).await? {
                    Created::Id(id) => id,
                    Created::Taken(_) => return Err(no("handle_taken")),
                    Created::HarnessOff(_) => return Err(no("harness_off")),
                };
                self.made.push(id.clone());
                let fields = ["handle", "displayName", "instructions", "model"]
                    .iter()
                    .filter_map(|k| {
                        let after = body.get(*k)?.clone();
                        Some(Field {
                            name: k,
                            before: Value::Null,
                            after,
                        })
                    })
                    .collect();
                self.note(conn, &basis, "agent.created", &id, fields)
                    .await?;
                // 만들며 고른 모델도 고칠 때와 같은 기준으로 본다.
                if body.contains_key("model") {
                    let crosses = setting_pool::model_crosses(conn, &id, &basis.granted_by).await?;
                    let act = Action::AgentModel {
                        agent: &id,
                        crosses,
                    };
                    self.may(conn, act).await?;
                }
                for c in channels {
                    self.moved(conn, &id, c, true).await?;
                }
                Ok(())
            }
            Ask::Update { agent, body } => {
                let mut basis = None;
                if body.contains_key("handle") || body.contains_key("displayName") {
                    basis = Some(self.may(conn, Action::AgentRename { agent }).await?);
                }
                if body.contains_key("instructions") {
                    basis = Some(self.may(conn, Action::AgentBehavior { agent }).await?);
                }
                if body.contains_key("model") {
                    let person = self.person(conn).await?;
                    let crosses = setting_pool::model_crosses(conn, agent, &person).await?;
                    basis = Some(
                        self.may(conn, Action::AgentModel { agent, crosses })
                            .await?,
                    );
                }
                let basis = basis.ok_or_else(|| no("bad_request"))?;
                let Edited {
                    before,
                    after,
                    fields: definition,
                    stopped,
                } = edit_in(conn, &self.who.me, false, agent, body)
                    .await?
                    .map_err(no)?;
                // 표시 이름은 이름을 따라 바뀌기도 한다 — 보낸 칸이 아니라 앞뒤가 다른 칸을 적는다.
                let fields = ["handle", "displayName", "instructions", "model"]
                    .iter()
                    .map(|k| Field {
                        name: k,
                        before: before[*k].clone(),
                        after: after[*k].clone(),
                    })
                    .collect();
                self.note(conn, &basis, "agent.updated", agent, fields)
                    .await?;
                self.done.paused += stopped.n;
                if !stopped.ids.is_empty() {
                    self.done.pauses.push(Paused {
                        fields: definition,
                        stopped: stopped.ids,
                    });
                }
                Ok(())
            }
        }
    }
}

/// 대상의 id 를 싣는 칸.
pub(crate) const fn id_key(kind: Kind) -> &'static str {
    match kind {
        Kind::Automation => "automationId",
        Kind::Skill => "skillSlug",
        Kind::Agent => "agentId",
    }
}

/// 스레드 줄의 본문과 번역 표지. 이름은 가린 것만 받는다. 지우기는 다른 문장으로 적는다.
fn line(
    me: &str,
    batch: &str,
    n: usize,
    names: &[String],
    deleted: Option<Kind>,
) -> (String, Value) {
    let mut list = String::new();
    for name in names {
        let sep = if list.is_empty() { "" } else { ", " };
        if (list.encode_utf16().count() + name.encode_utf16().count() + 4) > MAX_NAMES {
            list.push_str(sep);
            list.push('…');
            break;
        }
        list.push_str(sep);
        list.push_str(name);
    }
    let (body, i18n) = match deleted {
        Some(Kind::Automation) => (
            format!("자동화를 지웠습니다: {list}"),
            json!({ "key": "system.setting.automationDeleted", "args": { "agentId": me, "names": list } }),
        ),
        Some(Kind::Skill) => (
            format!("스킬을 지웠습니다: {list}"),
            json!({ "key": "system.setting.skillDeleted", "args": { "agentId": me, "names": list } }),
        ),
        Some(Kind::Agent) => (
            format!("에이전트를 지웠습니다: {list}"),
            json!({ "key": "system.setting.deleted", "args": { "agentId": me, "names": list } }),
        ),
        None => (
            format!("설정 {n}건을 바꿨습니다: {list}"),
            json!({ "key": "system.setting.changed", "args": { "agentId": me, "n": n, "names": list } }),
        ),
    };
    (
        body,
        json!({ "settingChange": { "batchId": batch }, "i18n": i18n }),
    )
}

/// 두 변경이 같은 에이전트들을 다른 순서로 잡아 맞물리지 않게, 고칠 에이전트를 id 순으로 먼저 잠근다(순서는 [`grant_keep::lock`]).
pub(super) async fn lock_all(conn: &mut PgConnection, asks: &[Ask]) -> sqlx::Result<()> {
    let mut edits: Vec<(&str, bool)> = asks
        .iter()
        .filter_map(|a| match a {
            Ask::Update { agent, body } => Some((agent.as_str(), body.contains_key("model"))),
            Ask::Pool { agent, .. } => Some((agent.as_str(), true)),
            _ => None,
        })
        .collect();
    edits.sort_unstable();
    for (agent, _) in edits.iter().filter(|e| e.1) {
        sqlx::query(exec_credential::ALLOW_LOCK_SQL)
            .bind(agent)
            .execute(&mut *conn)
            .await?;
    }
    for (agent, _) in &edits {
        grant_keep::lock(conn, agent).await?;
    }
    // 넣기가 잡는 줄 잠금도 id 순으로 먼저 잡는다.
    let mut lines: Vec<&String> = asks
        .iter()
        .flat_map(|a| match a {
            Ask::Pool { ids, .. } => ids.as_slice(),
            _ => &[],
        })
        .collect();
    lines.sort_unstable();
    lines.dedup();
    for id in lines {
        sqlx::query(exec_key_remove::CREDENTIAL_LOCK_SQL)
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    let mut automations: Vec<&str> = asks
        .iter()
        .filter_map(|a| match a {
            Ask::AutomationUpdate { id, .. } | Ask::AutomationDelete { id } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    automations.sort_unstable();
    automations.dedup();
    for id in automations {
        sqlx::query("select 1 from automation where id = $1::uuid for update")
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    let mut skills: Vec<&str> = asks
        .iter()
        .filter_map(|a| match a {
            Ask::SkillUpdate { slug, .. } | Ask::SkillDelete { slug } => Some(slug.as_str()),
            _ => None,
        })
        .collect();
    skills.sort_unstable();
    skills.dedup();
    for slug in skills {
        sqlx::query("select 1 from workspace_skill where slug = $1 for update")
            .bind(slug)
            .execute(&mut *conn)
            .await?;
    }
    // 지우기는 부름에 하나뿐이다. 지정 줄보다 먼저 잡는다.
    for ask in asks {
        if let Ask::Delete { agent } = ask {
            agent_delete::lock(conn, agent).await?;
        }
    }
    Ok(())
}

struct Hook {
    who: Caller,
    asks: Vec<Ask>,
    guard: Option<Arc<LeakGuard>>,
    at: (String, String),
    out: Mutex<Option<Result<Done, Refused>>>,
}

impl std::fmt::Debug for Hook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hook").finish_non_exhaustive()
    }
}

impl Hook {
    async fn work(&self, conn: &mut PgConnection, message: &str) -> Result<Done, Stop> {
        lock_all(conn, &self.asks).await?;
        // 임대가 글을 세울 자리를 읽은 뒤 바뀌었으면 다른 스레드에 적히지 않게 멈춘다.
        if place(conn, &self.who.turn()).await?.as_ref() != Some(&self.at) {
            return Err(no(DenyWhy::NoTurn.code()));
        }
        let guard = self.guard.as_deref();
        let job = Job::run(conn, &self.who, guard, Mode::Direct, &self.asks).await?;
        job.write_line(conn, message).await?;
        Ok(job.done)
    }
}

impl BeforeCommit for Hook {
    fn run<'a>(
        &'a self,
        tx: &'a mut sqlx::Transaction<'static, sqlx::Postgres>,
        message_id: &'a str,
        _: &'a std::collections::HashSet<String>,
    ) -> BeforeCommitFuture<'a> {
        Box::pin(async move {
            let (out, rejected) = match self.work(tx, message_id).await {
                Ok(d) => (Ok(d), None),
                Err(Stop::No(r)) => {
                    let rejection = Rejection {
                        status: 409,
                        code: r.code.into(),
                        message: String::new(),
                    };
                    (Err(r), Some(rejection))
                }
                Err(Stop::Db(e)) => return Err(e),
            };
            *self.out.lock().unwrap_or_else(|p| p.into_inner()) = Some(out);
            Ok(rejected)
        })
    }
}

/// 커밋한 뒤의 일. 사람이 되돌린 것([`super::setting_revert`])이면 `me` 가 그 사람이고, 로그인한 앱에서 고친 것으로 알린다.
pub(super) async fn after(st: &PostState, me: &Account, done: &Done) {
    let session = me.kind == "human";
    super::perm_card::refresh_mandate_cards(&st.write, &done.ended).await;
    for p in &done.pauses {
        let cause = grant_pause::Cause::Definition;
        grant_pause::notify(grant_pause::Stop::new(
            &me.id,
            session,
            cause,
            &p.fields,
            p.stopped.clone(),
        ));
    }
    if !done.line_stops.is_empty() {
        grant_pause::notify_line(me, session, done.line_stops.clone());
    }
    for (agent, line) in &done.lines {
        exec_credential_push::line_changed(&st.write, agent, line);
    }
    for (channel, agent, add) in &done.moves {
        let told = match add {
            true => tell_added(st, me, channel, agent).await,
            false => tell_dropped(st, me, channel, agent).await,
        };
        if let Err(e) = told {
            eprintln!(
                "core: channel member change not announced ({})",
                crate::db_trace::kind(&e)
            );
        }
    }
}

async fn run(
    st: PostState,
    guard: Option<Arc<LeakGuard>>,
    who: Caller,
    asks: Vec<Ask>,
) -> sqlx::Result<Result<Done, Refused>> {
    if !super::setting_delegate::on() {
        return Ok(Err(Refused::new(DenyWhy::Off.code())));
    }
    let at = place(&mut *st.write.acquire().await?, &who.turn()).await?;
    let Some((channel, thread)) = at else {
        return Ok(Err(Refused::new(DenyWhy::NoTurn.code())));
    };
    let audience = audience_for(&st.write, &channel).await?.to_json();
    let is_dm = channel_is_dm(&st.write, &channel).await?;
    let input = PostBody {
        body: "설정을 바꿨습니다".into(),
        attachment_ids: Vec::new(),
        thread_root: Some(thread.clone()),
        also_in_channel: false,
    };
    let me = who.me.clone();
    let hook = Hook {
        who: who.clone(),
        asks: asks.clone(),
        guard: guard.clone(),
        at: (channel.clone(), thread),
        out: Mutex::new(None),
    };
    let origin = Origin {
        // 서버가 남기는 기록 줄이다 — 이 에이전트가 맡은 일의 결과로 세지 않고 아무도 부르지 않는다.
        system: true,
        server_notice: true,
        no_mentions: true,
        before_commit: Some(&hook),
        ..Origin::default()
    };
    let out = post_in_tx(
        &st, &channel, &me.id, true, &input, None, &audience, is_dm, &origin,
    )
    .await?;
    let posted = matches!(out, Outcome::Posted { .. });
    let got = hook.out.lock().unwrap_or_else(|p| p.into_inner()).take();
    Ok(match (posted, got) {
        (true, Some(Ok(done))) => {
            after(&st, &me, &done).await;
            Ok(done)
        }
        (false, Some(Err(r))) if r.code == "needs_approval" && setting_card::ready() => {
            Err(setting_card::raise(&st, guard, who, asks, r).await?)
        }
        (false, Some(Err(r))) => Err(r),
        // 글을 세우지 못했으면 아무것도 적용되지 않았다.
        _ => Err(Refused::new("thread_unavailable")),
    })
}

/// 변경들을 한꺼번에 적용한다. 요청이 끊겨도 시작한 일은 커밋과 알림까지 끝낸다.
pub async fn apply(
    st: &PostState,
    guard: Option<Arc<LeakGuard>>,
    who: Caller,
    asks: Vec<Ask>,
) -> sqlx::Result<Result<Done, Refused>> {
    super::agent_disable::detached(run(st.clone(), guard, who, asks))
        .await
        .unwrap_or(Err(sqlx::Error::WorkerCrashed))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0b5c2a1e-7d34-4f6a-9e81-3c2d4b5a6f70";
    const OTHER: &str = "0b5c2a1e-7d34-4f6a-9e81-3c2d4b5a6f71";
    const THIRD: &str = "0b5c2a1e-7d34-4f6a-9e81-3c2d4b5a6f72";

    #[test]
    fn takes_only_the_listed_fields() {
        let ask = |v: Value| parse(&json!({ "changes": [v] }));
        assert!(ask(json!({ "op": "update", "agentId": ID, "instructions": "x" })).is_ok());
        assert!(
            ask(
                json!({ "op": "create", "handle": "new-bot", "displayName": "n", "channels": [ID] })
            )
            .is_ok()
        );
        for k in [
            "ownerAccountId",
            "workingDir",
            "mcpServers",
            "codexSandbox",
            "invokeScope",
            "credentialScope",
            "mentionPermission",
            "harness",
            "disabled",
            "pool",
        ] {
            for mut v in [
                json!({ "op": "update", "agentId": ID, "instructions": "x" }),
                json!({ "op": "create", "handle": "new-bot", "displayName": "n" }),
                json!({ "op": "join", "agentId": ID, "channelId": ID }),
            ] {
                v[k] = json!("x");
                assert!(ask(v).unwrap_err().contains(k), "{k}");
            }
        }
        for v in [
            json!({ "op": "delete" }),
            json!({ "op": "delete", "agentId": ID, "force": true }),
            json!({ "op": "update", "agentId": ID }),
            json!({ "op": "update", "agentId": "me", "model": "m" }),
            json!({ "op": "update", "agentId": ID, "instructions": null }),
            json!({ "op": "create", "handle": "new-bot" }),
            json!({ "op": "join", "agentId": ID }),
            json!({ "op": "pool", "agentId": ID }),
            json!({ "op": "pool", "agentId": ID, "groups": [] }),
            json!({ "op": "pool", "agentId": ID, "groups": [[ID], [ID]] }),
            json!({ "op": "pool", "agentId": ID, "groups": [["me"]] }),
            json!("x"),
        ] {
            assert!(ask(v.clone()).is_err(), "{v}");
        }
        assert!(parse(&json!({ "changes": [] })).is_err());
        let many = vec![json!({ "op": "join", "agentId": ID, "channelId": ID }); MAX_CHANGES + 1];
        assert!(parse(&json!({ "changes": many })).is_err());
        assert!(parse(&json!({ "changes": [], "operator": ID })).is_err());
    }

    #[test]
    fn a_delete_stands_alone_and_every_change_survives_storage() {
        let all = json!([
            { "op": "create", "handle": "new-bot", "displayName": "n", "model": null, "channels": [ID] },
            { "op": "update", "agentId": ID, "instructions": "x" },
            { "op": "join", "agentId": ID, "channelId": ID },
            { "op": "leave", "agentId": ID, "channelId": ID },
            { "op": "pool", "agentId": ID, "groups": [[ID, OTHER], [THIRD]] },
            { "op": "automation.create", "name": "n", "body": "b", "channelId": ID, "trigger": { "kind": "webhook" }, "debounceSec": 5 },
            { "op": "automation.update", "automationId": ID, "enabled": false, "debounceSec": null },
            { "op": "skill.create", "slug": "pr-recipe", "body": "b" },
            { "op": "skill.update", "slug": "pr-recipe", "body": "b", "enabled": true },
            { "op": "skill.update", "slug": "pr-recipe", "enabled": false },
        ]);
        let asks = parse(&json!({ "changes": all })).unwrap();
        let again: Vec<Value> = asks.iter().map(Ask::to_json).collect();
        assert_eq!(parse(&json!({ "changes": again })).unwrap(), asks);
        let del = json!({ "op": "delete", "agentId": ID });
        let one = parse(&json!({ "changes": [del] })).unwrap();
        assert_eq!(one[0].to_json(), del);
        assert!(parse(&json!({ "changes": [del, all[1]] })).is_err());
        let del = json!({ "op": "automation.delete", "automationId": ID });
        let one = parse(&json!({ "changes": [del] })).unwrap();
        assert_eq!(one[0].to_json(), del);
        assert!(parse(&json!({ "changes": [del, all[1]] })).is_err());
        let del = json!({ "op": "skill.delete", "slug": "pr-recipe" });
        let one = parse(&json!({ "changes": [del] })).unwrap();
        assert_eq!(one[0].to_json(), del);
        assert!(parse(&json!({ "changes": [del, all[1]] })).is_err());
        for bad in [
            json!({ "op": "skill.create", "slug": "pr-recipe" }),
            json!({ "op": "skill.create", "slug": "Pr", "body": "b" }),
            json!({ "op": "skill.create", "slug": "pr-recipe", "body": "" }),
            json!({ "op": "skill.create", "slug": "pr-recipe", "body": "b", "approved": true }),
            json!({ "op": "skill.update", "slug": "pr-recipe" }),
            json!({ "op": "skill.update", "slug": "pr-recipe", "enabled": 1 }),
            json!({ "op": "automation.update", "automationId": ID }),
            json!({ "op": "automation.update", "automationId": ID, "ownerId": ID }),
            json!({ "op": "automation.update", "automationId": ID, "trigger": { "kind": "x" } }),
            json!({ "op": "automation.create", "name": "n", "body": "b", "channelId": ID }),
            json!({ "op": "automation.create", "name": "n", "body": "b", "channelId": ID, "trigger": { "kind": "webhook" }, "enabled": true }),
        ] {
            assert!(parse(&json!({ "changes": [bad] })).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_name_list_fits_the_apps_limit() {
        let names: Vec<String> = (0..30).map(|i| format!("agent-number-{i}")).collect();
        let (body, meta) = line("me", "b", 30, &names, None);
        let list = meta["i18n"]["args"]["names"].as_str().unwrap();
        assert!(list.len() <= MAX_NAMES && list.ends_with('…'), "{list}");
        assert!(body.ends_with(list));
    }
}
