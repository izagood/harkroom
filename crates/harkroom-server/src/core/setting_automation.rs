//! 설정을 맡은 에이전트의 자동화 만들기·고치기·켜고 끄기·지우기 — [`super::setting_apply`] 의 [`Job`] 안에서 돈다.
//!
//! - 주인은 언제나 지정한 사람이다. 채널에는 그 사람과 이 에이전트가 모두 쓸 수 있어야 한다.
//! - 바로 적용한 내용의 글은 이 에이전트 이름으로 나가고([`super::automation_speaker`]) 사람의 승인으로 남지 않는다. 주인이 승인 카드에서
//!   승인하면 새로 만든 것과 주인의 글이던 것은 주인 이름으로 나가고, 에이전트의 글이던 것은 에이전트 이름으로 남는다.
//! - 쓰기는 사람이 고칠 때와 같은 길([`super::automation_patch::write_in`])이다.
//! - 수신 키는 읽지도 기록하지도 않는다. 시작 조건을 바꿔 지워졌으면 그 사실만 감사에 남는다.
use super::automation_delete::DELETE_SQL;
use super::automation_failure::check_in;
use super::automation_patch::{Cur, Writer, load, write_in};
use super::automation_speaker;
use super::mcp::automation_propose::{
    PatchArgs, can_post_in, parse_patch, parse_rest, stringify_ordered, zod_trigger_order,
};
use super::setting_apply::{Job, Mode, Stop, no};
use super::setting_change::{Field, Kind};
use super::setting_judge::{Action, Basis};
use crate::loops::automation::end_automation_mandates_tx;
use serde_json::{Map, Value, json};
use sqlx::PgConnection;

/// 쓰기 풀에 더 있어야 하는 것(자동화 라우트들이 쓰는 권한은 `main.rs` 가 함께 본다).
fn available() -> Result<(), Stop> {
    match automation_speaker::ready() && automation_speaker::sweeps() {
        true => Ok(()),
        false => Err(no("automation_change_unavailable")),
    }
}

/// 모으는 창은 밖에서 오는 이벤트에만 뜻이 있다.
fn no_window(trigger: &Value) -> bool {
    let kind = trigger.get("kind").and_then(Value::as_str);
    matches!(kind, Some("schedule" | "failure"))
}

fn field(name: &'static str, before: Value, after: Value) -> Field<'static> {
    Field {
        name,
        before,
        after,
    }
}

impl Job<'_> {
    /// 이 자동화가 그 채널에서 이 조건으로 돌 수 있나.
    async fn fits(
        &self,
        conn: &mut PgConnection,
        basis: &Basis,
        channel: &str,
        trigger: &Value,
    ) -> Result<(), Stop> {
        if !can_post_in(conn, &basis.granted_by, channel).await? {
            return Err(no("channel_not_open"));
        }
        if !can_post_in(conn, &basis.agent, channel).await? {
            return Err(no("agent_not_in_channel"));
        }
        match check_in(conn, &basis.granted_by, trigger).await? {
            Some(r) => Err(no(r.code())),
            None => Ok(()),
        }
    }

    pub(super) async fn automation_create(
        &mut self,
        conn: &mut PgConnection,
        body: &Map<String, Value>,
    ) -> Result<(), Stop> {
        available()?;
        let a = parse_rest(&Value::Object(body.clone())).ok_or_else(|| no("bad_request"))?;
        let act = Action::AutomationCreate {
            channel: &a.channel,
        };
        let basis = self.may(conn, act).await?;
        self.fits(conn, &basis, &a.channel, &a.trigger).await?;
        let trigger = stringify_ordered(&a.trigger, &zod_trigger_order);
        let now = super::msg_post::now_ms();
        let next = super::automation_approve::initial_next_at(&trigger, now)
            .ok_or_else(|| no("bad_request"))?;
        let debounce = a.debounce.filter(|d| *d > 0 && !no_window(&a.trigger));
        let view: String = sqlx::query_scalar(super::automations_read::CREATE_SQL)
            .bind(&basis.granted_by)
            .bind(&a.channel)
            .bind(&a.name)
            .bind(&a.body)
            .bind(&trigger)
            .bind(next)
            .bind(debounce)
            .bind(false)
            .fetch_one(&mut *conn)
            .await?;
        let view: Value = serde_json::from_str(&view).map_err(|_| no("internal"))?;
        let id = view["id"]
            .as_str()
            .ok_or_else(|| no("internal"))?
            .to_owned();
        if matches!(self.mode, Mode::Direct) {
            automation_speaker::set(conn, &id, Some(&basis.agent)).await?;
        }
        self.made.push(id.clone());
        let fields = vec![
            field("name", Value::Null, json!(a.name)),
            field("body", Value::Null, json!(a.body)),
            field("channelId", Value::Null, json!(a.channel)),
            field("trigger", Value::Null, a.trigger),
            field("debounceSec", Value::Null, json!(debounce)),
            field("enabled", Value::Null, view["enabled"].clone()),
        ];
        let target = (Kind::Automation, id.as_str(), a.name.as_str());
        self.write(conn, &basis, "automation.created", target, fields)
            .await?;
        self.speaks_as_owner();
        Ok(())
    }

    /// 방금 적은 변경의 카드 줄에, 승인하면 이 글이 승인한 사람 이름으로 나간다고 표시한다.
    fn speaks_as_owner(&mut self) {
        if let Some(last) = self.shown.last_mut() {
            last["speaksAsOwner"] = json!(true);
        }
    }

    /// 판정한 뒤 잠그고 읽는다. 끝 칸은 지금 글쓴이인 에이전트다.
    async fn mine(
        &mut self,
        conn: &mut PgConnection,
        id: &str,
        action: Action<'_>,
    ) -> Result<(Basis, Cur, Option<String>), Stop> {
        available()?;
        let basis = self.may(conn, action).await?;
        let cur = load(conn, id, &basis.granted_by).await?;
        let cur = cur.ok_or_else(|| no("not_found"))?;
        let speaker = automation_speaker::get(conn, id).await?;
        // 카드는 바뀔 칸만 보이지만 승인하는 것은 지금 값과 합친 자동화다 — 그 사이 다른 칸이 바뀌어도 승인되지 않게 전부 해시에 넣는다.
        self.seen.push(json!([
            id,
            cur.name,
            cur.body,
            cur.channel,
            cur.trigger,
            cur.enabled,
            cur.debounce,
            speaker
        ]));
        Ok((basis, cur, speaker))
    }

    pub(super) async fn automation_update(
        &mut self,
        conn: &mut PgConnection,
        id: &str,
        body: &Map<String, Value>,
    ) -> Result<(), Stop> {
        let asked = parse_patch(&Value::Object(body.clone())).ok_or_else(|| no("bad_request"))?;
        let channel = asked.channel.as_deref();
        let act = Action::AutomationEdit { id, channel };
        let (basis, cur, speaker) = self.mine(conn, id, act).await?;
        // 승인을 기다리는 제안은 주인이 정한다 — 켜거나 고쳐서 승인을 건너뛰지 못한다.
        if !cur.approved {
            return Err(no("not_approved"));
        }
        // 정말 바뀌는 칸만 남긴다.
        let trigger = asked.trigger.filter(|t| *t != cur.trigger);
        let window = match no_window(trigger.as_ref().unwrap_or(&cur.trigger)) {
            true => None,
            false => asked.debounce.unwrap_or(cur.debounce).filter(|d| *d > 0),
        };
        let p = PatchArgs {
            name: asked.name.filter(|v| *v != cur.name),
            channel: asked
                .channel
                .map(|c| c.to_lowercase())
                .filter(|v| *v != cur.channel),
            body: asked.body.filter(|v| *v != cur.body),
            debounce: (window != cur.debounce.filter(|d| *d > 0)).then_some(window),
            enabled: asked.enabled.filter(|v| *v != cur.enabled),
            trigger,
        };
        if p == PatchArgs::default() {
            return Ok(());
        }
        // 끄기만 하는 것은 채널이 닫혔어도 된다.
        let off = PatchArgs {
            enabled: Some(false),
            ..PatchArgs::default()
        };
        if p != off {
            let channel = p.channel.as_ref().unwrap_or(&cur.channel);
            let trigger = p.trigger.as_ref().unwrap_or(&cur.trigger);
            self.fits(conn, &basis, channel, trigger).await?;
        }
        let keyed: bool = sqlx::query_scalar(
            "select ingress_enabled_at is not null from automation where id = $1::uuid",
        )
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
        let by = match self.mode {
            Mode::Direct => Writer::Agent(&basis.agent),
            // 돌려 볼 때도 승인한 것처럼 쓴다 — 한 부름에서 두 번 고치면 둘째가 읽는 값이 해시에 든다.
            Mode::Preview | Mode::Approved(_) => Writer::Approved(&basis.agent),
        };
        let wrote = write_in(conn, id, &basis.granted_by, &cur, &p, by).await?;
        let wrote = wrote.map_err(|_| no("bad_request"))?;
        if keyed && p.trigger.as_ref().is_some_and(no_window) {
            self.extra.insert("ingressCleared".into(), json!(true));
        }
        let mut fields = Vec::new();
        if let Some(v) = &p.name {
            fields.push(field("name", json!(cur.name), json!(v)));
        }
        if let Some(v) = &p.body {
            fields.push(field("body", json!(cur.body), json!(v)));
        }
        if let Some(v) = &p.channel {
            fields.push(field("channelId", json!(cur.channel), json!(v)));
        }
        if let Some(v) = &p.trigger {
            fields.push(field("trigger", cur.trigger.clone(), v.clone()));
        }
        if let Some(v) = &p.debounce {
            fields.push(field("debounceSec", json!(cur.debounce), json!(v)));
        }
        if let Some(v) = p.enabled {
            fields.push(field("enabled", json!(cur.enabled), json!(v)));
        }
        let name = p.name.as_ref().unwrap_or(&cur.name);
        let target = (Kind::Automation, id, name.as_str());
        self.write(conn, &basis, "automation.updated", target, fields)
            .await?;
        if p.body.is_some() && speaker.is_none() {
            self.speaks_as_owner();
        }
        self.done.ended.extend(wrote.ended);
        Ok(())
    }

    pub(super) async fn automation_delete(
        &mut self,
        conn: &mut PgConnection,
        id: &str,
    ) -> Result<(), Stop> {
        let (basis, cur, _) = self.mine(conn, id, Action::AutomationDelete { id }).await?;
        let gone: Option<String> = sqlx::query_scalar(DELETE_SQL)
            .bind(id)
            .bind(&basis.granted_by)
            .fetch_optional(&mut *conn)
            .await?;
        if gone.is_none() {
            return Err(no("not_found"));
        }
        let ended = end_automation_mandates_tx(conn, id, "automation_off").await?;
        self.done.ended.extend(ended);
        let fields = vec![
            field("deleted", json!(false), json!(true)),
            field("name", json!(cur.name), Value::Null),
        ];
        let target = (Kind::Automation, id, cur.name.as_str());
        self.write(conn, &basis, "automation.deleted", target, fields)
            .await?;
        Ok(())
    }
}
