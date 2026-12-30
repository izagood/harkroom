//! 에이전트가 「같은 실패가 되풀이되면」 자동화를 제안하고(MCP `automation.propose`) 주인이 승인하는 길을 실제 Postgres 로 본다.
//! - 지켜볼 채널은 부른 에이전트가 아니라 주인의 눈으로 본다. 제안은 꺼진 채 승인을 기다린다.
//! - 승인하는 순간의 채널 권한과 스위치를 다시 본다. 거절이면 제안이 그대로 남아 나중에 다시 승인할 수 있다.
//!
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
mod common;

use axum::http::Method;
use harkroom_server::auth::{Account, AuthPools, hash_token};
use harkroom_server::core::automation_approve::{ApproveState, routes};
use harkroom_server::core::mcp::automation_propose::answer;
use harkroom_server::core::{automation_patch, automations_read};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn account(pool: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn channel(pool: &PgPool, name: &str, visibility: &str) -> String {
    sqlx::query_scalar(
        "insert into channel(name, kind, visibility) values ($1, 'standard', $2) returning id::text",
    )
    .bind(name)
    .bind(visibility)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn join(pool: &PgPool, channel: &str, account: &str) {
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(channel)
        .bind(account)
        .execute(pool)
        .await
        .unwrap();
}

/// 스위치 값은 프로세스에서 한 번만 읽는다 — 시험마다 프로세스가 따로인 `scripts/db-tests.sh` 로 돌린다.
fn switch(v: &str) {
    unsafe { std::env::set_var("HARKROOM_FAILURE_REPEAT", v) };
}

/// (켜짐, 승인됨).
async fn state(pool: &PgPool, id: &str) -> (bool, bool) {
    sqlx::query_as("select enabled, approved_at is not null from automation where id = $1::uuid")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

struct World {
    pool: PgPool,
    tag: String,
    owner: String,
    me: Account,
    open: String,
    bearer: String,
    base: String,
}

impl World {
    /// 주인 하나, 그 사람의 에이전트 하나, 공개 채널 하나, 승인 라우트.
    async fn new(url: &str) -> Self {
        let pool = PgPool::connect(url).await.unwrap();
        let tag = format!("apf{}", std::process::id());
        let owner = account(&pool, &format!("{tag}-owner"), "human").await;
        let bot = account(&pool, &format!("{tag}-bot"), "agent").await;
        sqlx::query(
            "insert into agent_config (account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&bot)
        .bind(&owner)
        .execute(&pool)
        .await
        .unwrap();
        let token = format!("{tag}-sess");
        sqlx::query(
            "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
        )
        .bind(hash_token(&token))
        .bind(&owner)
        .execute(&pool)
        .await
        .unwrap();
        let r = routes(
            ApproveState {
                read: pool.clone(),
                write: pool.clone(),
            },
            AuthPools {
                read: pool.clone(),
                write: Some(pool.clone()),
            },
            Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        let p = automation_patch::routes(
            automation_patch::PatchState {
                read: pool.clone(),
                write: pool.clone(),
            },
            AuthPools {
                read: pool.clone(),
                write: Some(pool.clone()),
            },
            Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        let l = automations_read::routes(
            pool.clone(),
            AuthPools {
                read: pool.clone(),
                write: Some(pool.clone()),
            },
            Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        let router = r.router.merge(p.router).merge(l.router);
        Self {
            open: channel(&pool, &format!("{tag}-open"), "public").await,
            me: Account {
                id: bot,
                handle: format!("{tag}-bot"),
                display_name: "bot".into(),
                kind: "agent".into(),
                is_admin: false,
                role: "member".into(),
                status: "active".into(),
                status_text: None,
                avatar_attachment_id: None,
            },
            bearer: format!("Bearer {token}"),
            base: format!("http://{}", common::serve(router).await),
            pool,
            tag,
            owner,
        }
    }

    async fn propose(&self, watch: &[&str]) -> Value {
        self.call(
            &json!({ "name": "되풀이된 실패", "channelId": self.open, "body": "@fixer 봐 줘",
                     "trigger": { "kind": "failure", "channelIds": watch } }),
        )
        .await
    }

    async fn call(&self, args: &Value) -> Value {
        let r = answer(&self.pool, &self.pool, &self.me, args)
            .await
            .expect("answered");
        let r: Value = serde_json::from_str(&r).unwrap();
        serde_json::from_str(r["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    async fn approve(&self, id: &str) -> (u16, String) {
        self.send(Method::POST, &format!("/automations/{id}/approve"))
            .await
    }

    async fn get(&self) -> Value {
        let h = [("authorization", self.bearer.as_str())];
        let (_, _, b) = common::send(&self.base, Method::GET, "/automations", &h, "").await;
        serde_json::from_str(&b).unwrap()
    }

    /// (상태, 오류 코드).
    async fn send(&self, method: Method, path: &str) -> (u16, String) {
        let h = [("authorization", self.bearer.as_str())];
        let (s, _, b) = common::send(&self.base, method, path, &h, "").await;
        let v: Value = serde_json::from_str(&b).unwrap_or(Value::Null);
        (
            s.as_u16(),
            v["error"]["code"].as_str().unwrap_or_default().to_owned(),
        )
    }

    async fn rows(&self) -> i64 {
        sqlx::query_scalar("select count(*) from automation where owner_id = $1::uuid")
            .bind(&self.owner)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn agent_proposes_and_owner_approves() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    switch("shadow");
    let w = World::new(&url).await;
    let bots_only = channel(&w.pool, &format!("{}-bots", w.tag), "private").await;
    let owners = channel(&w.pool, &format!("{}-owners", w.tag), "private").await;
    join(&w.pool, &bots_only, &w.me.id).await;
    join(&w.pool, &owners, &w.owner).await;

    // 에이전트가 들어가 있어도 주인이 못 보는 채널이면 거절한다. 없는 채널도 같은 답이다.
    let hidden = w.propose(&[&w.open, &bots_only]).await;
    assert!(
        hidden.to_string().contains("watch_channel_hidden"),
        "{hidden}"
    );
    assert_eq!(
        w.propose(&["99999999-9999-4999-8999-999999999999"]).await,
        hidden
    );
    assert_eq!(w.rows().await, 0, "거절된 제안은 남지 않는다");

    // 주인만 보는 채널은 에이전트가 못 봐도 된다.
    let saved = w.propose(&[&w.open, &owners]).await;
    let a = &saved["automation"];
    assert_eq!(
        a["trigger"],
        json!({ "kind": "failure", "channelIds": [w.open, owners] })
    );
    assert_eq!(a["ownerId"], w.owner.as_str());
    assert_eq!(a["proposedBy"], w.me.id.as_str());
    let id = a["id"].as_str().unwrap();
    assert_eq!(state(&w.pool, id).await, (false, false));

    sqlx::query("delete from channel_member where channel_id = $1::uuid and account_id = $2::uuid")
        .bind(&owners)
        .bind(&w.owner)
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(w.approve(id).await, (403, "watch_channel_hidden".into()));
    assert_eq!(
        state(&w.pool, id).await,
        (false, false),
        "거절은 아무것도 바꾸지 않는다"
    );
    join(&w.pool, &owners, &w.owner).await;
    assert_eq!(w.approve(id).await, (200, String::new()));
    assert_eq!(state(&w.pool, id).await, (true, true));
}

#[tokio::test]
async fn switched_off_refuses_proposal_and_approval() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    switch("off");
    let w = World::new(&url).await;
    let got = w.propose(&[&w.open]).await.to_string();
    assert!(got.contains("failure_trigger_off"), "{got}");
    assert_eq!(w.rows().await, 0);

    // 켜져 있을 때 낸 제안 — 그 뒤에 스위치가 꺼졌다.
    let id: String = sqlx::query_scalar(
        "insert into automation(owner_id, proposed_by, channel_id, name, body, trigger, enabled, approved_at) \
         values ($1::uuid, $2::uuid, $3::uuid, 'n', 'b', jsonb_build_object('kind', 'failure', 'channelIds', jsonb_build_array($3::text)), \
                 false, null) returning id::text",
    )
    .bind(&w.owner)
    .bind(&w.me.id)
    .bind(&w.open)
    .fetch_one(&w.pool)
    .await
    .unwrap();
    assert_eq!(w.approve(&id).await, (409, "failure_trigger_off".into()));
    assert_eq!(state(&w.pool, &id).await, (false, false));
}

/// 이미 승인된 자동화의 수정 제안 — 승인 전에는 그대로 돌고, 승인은 화면에서 본 그 제안에만 듣는다.
#[tokio::test]
async fn agent_edits_an_approved_automation_only_through_its_owner() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    switch("shadow");
    let w = World::new(&url).await;
    let owners = channel(&w.pool, &format!("{}-owners", w.tag), "private").await;
    let hidden = channel(&w.pool, &format!("{}-hidden", w.tag), "private").await;
    join(&w.pool, &owners, &w.owner).await;
    // 밖에서 부르는 조건으로 돌던 것. 이름은 뒤에서 주인이 따로 고친다.
    const ROW: &str = "insert into automation(owner_id, channel_id, name, body, trigger, debounce_sec, ingress_enabled_at, ingress_token_hash) \
         values ($1::uuid, $2::uuid, '되풀이된 실패', '@fixer 봐 줘', '{\"kind\":\"webhook\"}', 60, now(), $3) returning id::text";
    let row = async |owner: &str, key: &str| -> String {
        sqlx::query_scalar(ROW)
            .bind(owner)
            .bind(&w.open)
            .bind(key)
            .fetch_one(&w.pool)
            .await
            .unwrap()
    };
    let id = row(&w.owner, &format!("{}-k1", w.tag)).await;
    let stranger = account(&w.pool, &format!("{}-other", w.tag), "human").await;
    let theirs = row(&stranger, &format!("{}-k2", w.tag)).await;
    let args = |id: &str, watch: &[&str]| {
        json!({ "automationId": id, "name": "되풀이된 실패", "channelId": w.open, "body": "@fixer 봐 줘",
                "trigger": { "kind": "failure", "channelIds": watch } })
    };
    let code = |v: Value| v["error"]["code"].as_str().unwrap_or_default().to_owned();
    let trigger = async || -> Value {
        sqlx::query_scalar("select trigger from automation where id = $1::uuid")
            .bind(&id)
            .fetch_one(&w.pool)
            .await
            .unwrap()
    };

    // 남의 것·없는 것은 같은 답이다. 다른 사람에게 돌릴 수도 없다.
    let none = w
        .call(&args("99999999-9999-4999-8999-999999999999", &[&w.open]))
        .await;
    assert_eq!(code(none.clone()), "not_found");
    assert_eq!(w.call(&args(&theirs, &[&w.open])).await, none);
    let mut to_other = args(&theirs, &[&w.open]);
    to_other["forHandle"] = json!(format!("{}-other", w.tag));
    assert_eq!(code(w.call(&to_other).await), "forbidden");
    assert_eq!(
        code(w.call(&args(&id, &[&hidden])).await),
        "watch_channel_hidden"
    );
    let mut same = args(&id, &[]);
    same["trigger"] = json!({ "kind": "webhook" });
    assert_eq!(code(w.call(&same).await), "no_change");
    let pending = w.propose(&[&w.open]).await;
    let pending = pending["automation"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        code(w.call(&args(&pending, &[&owners])).await),
        "not_approved"
    );
    assert_eq!(w.get().await["edits"], json!([]));

    let first = w.call(&args(&id, &[&w.open])).await;
    assert_eq!(first["edit"]["changed"], json!(["trigger"]));
    let first = first["edit"]["id"].as_str().unwrap().to_owned();
    let second = w.call(&args(&id, &[&w.open, &owners])).await;
    let second = second["edit"]["id"].as_str().unwrap().to_owned();
    let edits = w.get().await["edits"].clone();
    assert_eq!(edits.as_array().unwrap().len(), 1, "{edits}");
    assert_eq!(edits[0]["id"], second.as_str());
    assert_eq!(edits[0]["automationId"], id.as_str());
    assert_eq!(edits[0]["proposedBy"], w.me.id.as_str());
    assert_eq!(edits[0]["name"], Value::Null, "그대로인 칸은 싣지 않는다");
    assert_eq!(
        trigger().await,
        json!({ "kind": "webhook" }),
        "승인 전에는 그대로"
    );

    let approve = |edit: &str| format!("/automations/{id}/edits/{edit}/approve");
    // 본 뒤에 바뀐 제안, 남의 자동화에 붙인 경로에는 듣지 않는다.
    assert_eq!(
        w.send(Method::POST, &approve(&first)).await,
        (409, "edit_changed".into())
    );
    assert_eq!(
        w.send(
            Method::DELETE,
            &format!("/automations/{theirs}/edits/{second}")
        )
        .await,
        (409, "edit_changed".into())
    );
    // 승인하는 순간의 채널 권한을 다시 본다 — 거절이면 제안도 남는다.
    sqlx::query("delete from channel_member where channel_id = $1::uuid and account_id = $2::uuid")
        .bind(&owners)
        .bind(&w.owner)
        .execute(&w.pool)
        .await
        .unwrap();
    assert_eq!(
        w.send(Method::POST, &approve(&second)).await,
        (403, "watch_channel_hidden".into())
    );
    assert_eq!(trigger().await, json!({ "kind": "webhook" }));
    assert_eq!(w.get().await["edits"][0]["id"], second.as_str());
    join(&w.pool, &owners, &w.owner).await;

    // 그 사이 주인이 고친 다른 칸과 꺼 둔 상태는 승인해도 그대로다.
    sqlx::query(
        "update automation set name = '내가 고친 이름', enabled = false where id = $1::uuid",
    )
    .bind(&id)
    .execute(&w.pool)
    .await
    .unwrap();
    assert_eq!(
        w.send(Method::POST, &approve(&second)).await,
        (200, String::new())
    );
    assert_eq!(
        trigger().await,
        json!({ "kind": "failure", "channelIds": [w.open, owners] })
    );
    let after: (String, bool, Option<i32>, bool) = sqlx::query_as(
        "select name, enabled, debounce_sec, ingress_token_hash is null and ingress_enabled_at is null \
         from automation where id = $1::uuid",
    )
    .bind(&id)
    .fetch_one(&w.pool)
    .await
    .unwrap();
    assert_eq!(after, ("내가 고친 이름".into(), false, None, true));
    assert_eq!(w.get().await["edits"], json!([]));
    assert_eq!(
        w.send(Method::POST, &approve(&second)).await,
        (409, "edit_changed".into()),
        "두 번 듣지 않는다"
    );

    // 거절은 제안만 지운다.
    let third = w.call(&args(&id, &[&w.open])).await;
    let third = third["edit"]["id"].as_str().unwrap().to_owned();
    let path = format!("/automations/{id}/edits/{third}");
    assert_eq!(w.send(Method::DELETE, &path).await, (204, String::new()));
    assert_eq!(
        trigger().await,
        json!({ "kind": "failure", "channelIds": [w.open, owners] })
    );
    assert_eq!(w.get().await["edits"], json!([]));
}
