//! 에이전트의 역할(342)을 실제 Postgres 와 HTTP 로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use axum::http::Method;
use harkroom_server::auth::{AuthPools, MetricsToken, hash_token};
use harkroom_server::core::agent_role;
use harkroom_server::core::setting_delegate::DelegateState;
use harkroom_server::routes::{self, AppState, MOVED};
use serde_json::{Value, json};
use setting_world::{World, build};
use std::sync::Arc;

mod common;
mod setting_world;

struct Here {
    x: World,
    base: String,
}

const AGENT_PAT: &str = "Bearer role-agent-pat";

async fn here() -> Option<Here> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let x = build(&url).await;
    let cors = || Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let front = routes::router(
        AppState {
            pool: x.pool.clone(),
            write: Some(x.pool.clone()),
            trust: Default::default(),
            cors: cors(),
            metrics_token: MetricsToken::from_env_value(None),
        },
        MOVED,
    );
    let ours = agent_role::routes(
        DelegateState {
            write: x.pool.clone(),
            trust: Arc::default(),
        },
        AuthPools {
            read: x.pool.clone(),
            write: Some(x.pool.clone()),
        },
        cors(),
    );
    let base = format!("http://{}", common::serve(ours.router.merge(front)).await);
    x.run(
        "insert into pat(token_hash, account_id, label) values ($1, $2::uuid, 't')",
        &[
            &hash_token(AGENT_PAT.trim_start_matches("Bearer ")),
            &x.bot.id,
        ],
    )
    .await;
    // 사람 묶음을 고치는 권한은 사람에게도 에이전트에게도 같은 것이다.
    for who in [&x.bot.id, &x.a.0.id] {
        x.run(
            "insert into account_grant(account_id, capability, scope, granted_by) values ($1::uuid, 'channel.manage', '', $2::uuid)",
            &[who, &x.admin.0.id],
        )
        .await;
    }
    Some(Here { x, base })
}

fn role(patch: Value) -> Value {
    let mut b = json!({
        "seen": null, "duty": "keep the build green", "kind": "personal", "groupId": null, "channelIds": [], "repos": [],
        "connectorIds": [], "starts": [], "acceptFrom": null, "acceptAgentIds": [],
    });
    for (k, v) in patch.as_object().unwrap() {
        b[k] = v.clone();
    }
    b
}

fn code(b: &Value) -> &str {
    b["error"]["code"].as_str().unwrap_or_default()
}

impl Here {
    async fn http(&self, m: Method, path: &str, token: &str, body: Value) -> (u16, Value) {
        let headers = [
            ("authorization", token),
            ("content-type", "application/json"),
        ];
        let (s, _, b) = common::send(&self.base, m, path, &headers, &body.to_string()).await;
        (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    async fn role(&self, m: Method, token: &str, body: Value) -> (u16, Value) {
        let path = format!("/agent-roles/{}", self.x.bot.id);
        self.http(m, &path, token, body).await
    }

    async fn group(&self) -> String {
        let (s, b) = self
            .http(
                Method::POST,
                "/handle-groups",
                &self.x.a.1,
                json!({ "handle": "crew", "displayName": "Crew" }),
            )
            .await;
        assert_eq!(s, 201, "{b}");
        b["id"].as_str().unwrap().to_owned()
    }

    async fn stopped(&self) -> Value {
        let (s, b) = self.role(Method::GET, &self.x.a.1, Value::Null).await;
        assert_eq!(s, 200, "{b}");
        b["role"]["stopped"].clone()
    }
}

#[tokio::test]
async fn only_the_owner_signed_in_to_the_app_writes_a_role() {
    let Some(h) = here().await else { return };
    let x = &h.x;
    for m in [Method::GET, Method::PUT, Method::DELETE] {
        let (s, b) = h.role(m, AGENT_PAT, role(json!({}))).await;
        assert_eq!((s, code(&b)), (403, "human_session_required"), "{b}");
    }
    for token in [&x.b.1, &x.admin.1] {
        let (s, b) = h.role(Method::PUT, token, role(json!({}))).await;
        assert_eq!((s, code(&b)), (403, "forbidden"), "{b}");
    }
    assert_eq!(h.role(Method::GET, &x.b.1, Value::Null).await.0, 403);
    // 게스트가 된 소유자는 맡기지 못한다.
    let guest = "update account set role = $2 where id = $1::uuid";
    x.run(guest, &[&x.a.0.id, "guest"]).await;
    let (s, b) = h.role(Method::PUT, &x.a.1, role(json!({}))).await;
    assert_eq!((s, code(&b)), (403, "forbidden"), "{b}");
    x.run(guest, &[&x.a.0.id, "member"]).await;
    let n: i64 = sqlx::query_scalar("select count(*) from agent_role")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);

    let (s, b) = h.role(Method::PUT, &x.a.1, role(json!({}))).await;
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["role"]["grantedBy"], json!(x.a.0.id));
    assert_eq!(b["usedForDecisions"], false);
    // 관리자 역할을 받은 에이전트도 거두거나 고치지 못한다.
    x.run(
        "update account set role = $2, is_admin = true where id = $1::uuid",
        &[&x.bot.id, "admin"],
    )
    .await;
    for m in [Method::PUT, Method::DELETE] {
        let (s, b) = h.role(m, AGENT_PAT, role(json!({ "seen": 1 }))).await;
        assert_eq!((s, code(&b)), (403, "human_session_required"), "{b}");
    }
    // 관리자는 보고 거둘 수 있지만 고치지 못한다.
    let (s, b) = h.role(Method::GET, &x.admin.1, Value::Null).await;
    assert_eq!(
        (s, &b["canEdit"], &b["canRevoke"]),
        (200, &json!(false), &json!(true))
    );
    let (s, b) = h.role(Method::DELETE, &x.admin.1, Value::Null).await;
    assert_eq!(
        (s, &b["last"]["closedBy"], &b["last"]["reason"]),
        (200, &json!(x.admin.0.id), &json!("revoked"))
    );
    assert_eq!(h.role(Method::DELETE, &x.a.1, Value::Null).await.0, 404);
}

#[tokio::test]
async fn work_is_taken_from_nobody_until_a_person_chooses() {
    let Some(h) = here().await else { return };
    let x = &h.x;
    let (_, b) = h.role(Method::GET, &x.a.1, Value::Null).await;
    assert_eq!(b["role"], Value::Null);
    // 초안에는 이 두 칸이 없다.
    for k in ["connectorIds", "acceptFrom"] {
        assert!(b["draft"].is_object() && b["draft"].get(k).is_none(), "{b}");
    }
    let (_, b) = h.role(Method::PUT, &x.a.1, role(json!({}))).await;
    assert_eq!(b["role"]["acceptFrom"], Value::Null);
    assert_eq!(b["role"]["accepts"], "none");
    assert_eq!(b["draft"], Value::Null);
    let stored: Option<String> =
        sqlx::query_scalar("select accept_from from agent_role where closed_at is null")
            .fetch_one(&x.pool)
            .await
            .unwrap();
    assert_eq!(stored, None, "the default is not written as a choice");

    let listed = json!({ "seen": 1, "acceptFrom": "listed", "acceptAgentIds": [x.second.id] });
    let (s, b) = h.role(Method::PUT, &x.a.1, role(listed)).await;
    assert_eq!((s, &b["role"]["accepts"]), (200, &json!("listed")), "{b}");
    // 자기 자신과 사람은 고를 수 없다.
    for id in [&x.bot.id, &x.b.0.id] {
        let bad = json!({ "seen": 2, "acceptFrom": "listed", "acceptAgentIds": [id] });
        let (s, b) = h.role(Method::PUT, &x.a.1, role(bad)).await;
        assert_eq!((s, code(&b)), (400, "not_available"), "{b}");
    }
}

#[tokio::test]
async fn an_edit_is_a_new_version_and_the_old_one_stays() {
    let Some(h) = here().await else { return };
    let x = &h.x;
    let first = json!({ "channelIds": [x.ch], "repos": ["acme/app"], "starts": ["schedule"] });
    assert_eq!(h.role(Method::PUT, &x.a.1, role(first)).await.0, 200);
    // 옛 화면은 덮어쓰지 못한다.
    for seen in [Value::Null, json!(7)] {
        let (s, b) = h
            .role(Method::PUT, &x.a.1, role(json!({ "seen": seen })))
            .await;
        assert_eq!((s, code(&b)), (409, "role_changed"), "{b}");
    }
    let (_, b) = h
        .role(
            Method::PUT,
            &x.a.1,
            role(json!({ "seen": 1, "duty": "two" })),
        )
        .await;
    assert_eq!(
        (&b["role"]["version"], &b["role"]["duty"]),
        (&json!(2), &json!("two"))
    );
    assert_eq!(b["role"]["channelIds"], json!([]));
    let old: (String, Vec<String>, String) =
        sqlx::query_as("select duty, repos, close_reason from agent_role where version = 1")
            .fetch_one(&x.pool)
            .await
            .unwrap();
    assert_eq!(
        old,
        (
            "keep the build green".into(),
            vec!["acme/app".into()],
            "replaced".into()
        )
    );
    // 거둔 뒤에 다시 맡기면 판이 이어진다.
    assert_eq!(h.role(Method::DELETE, &x.a.1, Value::Null).await.0, 200);
    let (_, b) = h.role(Method::PUT, &x.a.1, role(json!({}))).await;
    assert_eq!(b["role"]["version"], 3);

    // 지시문이 바뀌면 알리되 역할은 그대로다.
    assert_eq!(b["role"]["instructionsChanged"], false);
    x.run(
        "update agent_config set instructions = 'new' where account_id = $1::uuid",
        &[&x.bot.id],
    )
    .await;
    let (_, b) = h.role(Method::GET, &x.a.1, Value::Null).await;
    assert_eq!(
        (&b["role"]["instructionsChanged"], &b["role"]["version"]),
        (&json!(true), &json!(3))
    );
}

#[tokio::test]
async fn only_what_the_person_can_choose_is_stored() {
    let Some(h) = here().await else { return };
    let x = &h.x;
    let hidden: String = sqlx::query_scalar("insert into channel(name, kind, visibility) values ('role-hidden', 'standard', 'private') returning id::text")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    let connector: String = sqlx::query_scalar(
        "insert into api_connector(name, owner_account_id, base_url, auth_kind, methods) \
         values ('role-api', $1::uuid, 'https://example.invalid', 'none', array['GET']) returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let nobody = "00000000-0000-4000-8000-000000000001";
    for bad in [
        json!({ "channelIds": [hidden] }),
        json!({ "channelIds": [nobody] }),
        json!({ "connectorIds": [connector] }),
        json!({ "kind": "team", "groupId": nobody }),
    ] {
        let (s, b) = h.role(Method::PUT, &x.a.1, role(bad.clone())).await;
        assert_eq!((s, code(&b)), (400, "not_available"), "{bad} {b}");
    }
    x.run(
        "insert into account_grant(account_id, capability, scope, granted_by) values ($1::uuid, 'api.call', 'connector:' || $2, $3::uuid)",
        &[&x.bot.id, &connector, &x.a.0.id],
    )
    .await;
    let (_, b) = h.role(Method::GET, &x.a.1, Value::Null).await;
    assert_eq!(
        b["connectors"],
        json!([{ "id": connector, "name": "role-api" }])
    );
    let (s, b) = h
        .role(
            Method::PUT,
            &x.a.1,
            role(json!({ "connectorIds": [connector] })),
        )
        .await;
    assert_eq!(
        (s, &b["role"]["connectorIds"]),
        (200, &json!([connector])),
        "{b}"
    );
    // 다른 사람의 연결이 되면 이름도 id 도 주지 않고 수만 준다. 고르지도 못한다. 관리자는 본다.
    x.run(
        "update api_connector set owner_account_id = $2::uuid where id = $1::uuid",
        &[&connector, &x.b.0.id],
    )
    .await;
    let (_, b) = h.role(Method::GET, &x.a.1, Value::Null).await;
    assert_eq!(
        (
            &b["connectors"],
            &b["hiddenConnectors"],
            &b["role"]["connectorIds"],
            &b["role"]["hiddenConnectors"]
        ),
        (&json!([]), &json!(1), &json!([]), &json!(1)),
        "{b}"
    );
    assert!(!b.to_string().contains(&connector), "{b}");
    let seen = b["role"]["version"].clone();
    let again = json!({ "seen": seen, "connectorIds": [connector] });
    let (s, b) = h.role(Method::PUT, &x.a.1, role(again)).await;
    assert_eq!((s, code(&b)), (400, "not_available"), "{b}");
    let (_, b) = h.role(Method::GET, &x.admin.1, Value::Null).await;
    assert_eq!(
        (&b["role"]["connectorIds"], &b["role"]["hiddenConnectors"]),
        (&json!([connector]), &json!(0))
    );
}

#[tokio::test]
async fn the_draft_comes_from_recent_work_and_instructions() {
    let Some(h) = here().await else { return };
    let x = &h.x;
    let m = x.ready().await;
    x.run("update agent_config set instructions = E'Watch the build.\\n\\nMore.' where account_id = $1::uuid", &[&x.bot.id]).await;
    x.run(
        "insert into account_grant(account_id, capability, scope, granted_by) values ($1::uuid, 'repo.merge', 'repo:acme/app', $2::uuid), \
           ($1::uuid, 'repo.merge', 'repo:acme/*', $2::uuid)",
        &[&x.bot.id, &x.a.0.id],
    )
    .await;
    let (_, b) = h.role(Method::GET, &x.a.1, Value::Null).await;
    let want = json!({ "duty": "Watch the build.", "channelIds": [x.ch], "hiddenChannels": 0, "repos": ["acme/app"] });
    assert_eq!(
        b["draft"], want,
        "a grant for every repository is not a repository ({m})"
    );
    let n: i64 = sqlx::query_scalar("select count(*) from agent_role")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert_eq!(n, 0, "reading a draft stores nothing");

    // 맡기는 사람이 못 보는 채널은 초안에도 저장된 역할에도 수로만 나온다.
    x.run(
        "update channel set visibility = 'private' where id = $1::uuid",
        &[&x.ch],
    )
    .await;
    let (_, b) = h.role(Method::GET, &x.a.1, Value::Null).await;
    assert_eq!(
        (&b["draft"]["channelIds"], &b["draft"]["hiddenChannels"]),
        (&json!([]), &json!(1)),
        "{b}"
    );
    x.run(
        "update channel set visibility = 'public' where id = $1::uuid",
        &[&x.ch],
    )
    .await;
    let (s, _) = h
        .role(Method::PUT, &x.a.1, role(json!({ "channelIds": [x.ch] })))
        .await;
    assert_eq!(s, 200);
    x.run(
        "update channel set visibility = 'private' where id = $1::uuid",
        &[&x.ch],
    )
    .await;
    let (_, b) = h.role(Method::GET, &x.a.1, Value::Null).await;
    assert_eq!(
        (&b["role"]["channelIds"], &b["role"]["hiddenChannels"]),
        (&json!([]), &json!(1)),
        "{b}"
    );
}

#[tokio::test]
async fn a_group_used_by_a_role_is_changed_only_by_a_signed_in_person() {
    let Some(h) = here().await else { return };
    let x = &h.x;
    let g = h.group().await;
    let path = format!("/handle-groups/{g}");
    let members = format!("{path}/members");
    let who = json!({ "accountIds": [x.b.0.id] });
    // 이 스위치가 켜져 있으면 에이전트는 묶음에 아예 닿지 못한다. 꺼진 서버에서도 막히는지 본다.
    x.run("insert into switch_value (key, scope, value) values ('HARKROOM_SETTING_CHANGE', 'all', $1)", &["off"]).await;
    harkroom_server::core::switches::reload(&x.pool)
        .await
        .unwrap();
    // 역할이 쓰지 않는 묶음은 지금처럼 권한을 받은 에이전트도 고친다.
    let (st, b) = h.http(Method::POST, &members, AGENT_PAT, who.clone()).await;
    assert_eq!(st, 200, "{b}");

    let team = json!({ "kind": "team", "groupId": g, "acceptFrom": "team_members" });
    let (s, b) = h.role(Method::PUT, &x.a.1, role(team)).await;
    assert_eq!(
        (s, &b["role"]["accepts"]),
        (200, &json!("team_members")),
        "{b}"
    );
    for (m, p, body) in [
        (
            Method::POST,
            &members,
            json!({ "accountIds": [x.admin.0.id] }),
        ),
        (Method::DELETE, &members, who.clone()),
        (Method::PATCH, &path, json!({ "displayName": "Mine" })),
        (Method::DELETE, &path, Value::Null),
    ] {
        let (s, b) = h.http(m.clone(), p, AGENT_PAT, body).await;
        assert_eq!(
            (s, code(&b)),
            (403, "human_session_required"),
            "{m} {p} {b}"
        );
    }
    let left: Vec<String> = sqlx::query_scalar("select account_id::text from handle_group_member")
        .fetch_all(&x.pool)
        .await
        .unwrap();
    assert_eq!(left, vec![x.b.0.id.clone()]);
    // 멈춘 역할이 쓰는 묶음도 막는다 — 멈춘 사이에 바꿔 두는 길이 없게.
    let set = "update account set role = $2 where id = $1::uuid";
    x.run(set, &[&x.a.0.id, "guest"]).await;
    assert_eq!(
        h.http(Method::POST, &members, AGENT_PAT, who.clone())
            .await
            .0,
        403
    );
    x.run(set, &[&x.a.0.id, "member"]).await;
    // 로그인한 사람은 고친다. 묶음을 지우면 역할은 멈춘다.
    let admin = json!({ "accountIds": [x.admin.0.id] });
    assert_eq!(h.http(Method::POST, &members, &x.a.1, admin).await.0, 200);
    assert_eq!(h.stopped().await, Value::Null);
    assert_eq!(
        h.http(Method::DELETE, &path, &x.a.1, Value::Null).await.0,
        204
    );
    assert_eq!(h.stopped().await, "group_gone");
    // 거두면 묶음은 다시 예전 규칙이다.
    let other = h.group().await;
    let team = json!({ "seen": 1, "kind": "team", "groupId": other });
    assert_eq!(h.role(Method::PUT, &x.a.1, role(team)).await.0, 200);
    assert_eq!(h.role(Method::DELETE, &x.a.1, Value::Null).await.0, 200);
    let members = format!("/handle-groups/{other}/members");
    assert_eq!(h.http(Method::POST, &members, AGENT_PAT, who).await.0, 200);
}

#[tokio::test]
async fn a_role_stops_with_the_person_who_gave_it() {
    let Some(h) = here().await else { return };
    let x = &h.x;
    assert_eq!(h.role(Method::PUT, &x.a.1, role(json!({}))).await.0, 200);
    assert_eq!(h.stopped().await, Value::Null);
    let as_admin =
        async || h.role(Method::GET, &x.admin.1, Value::Null).await.1["role"]["stopped"].clone();
    let set = "update account set role = $2 where id = $1::uuid";
    x.run(set, &[&x.a.0.id, "guest"]).await;
    assert_eq!(as_admin().await, "granter_guest");
    x.run(set, &[&x.a.0.id, "member"]).await;
    x.run(
        "update account set disabled_at = now() where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    assert_eq!(as_admin().await, "granter_gone");
    x.run(
        "update account set disabled_at = null where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    // 이 서버를 거치지 않고 바뀐 소유자.
    x.run(
        "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid",
        &[&x.bot.id, &x.b.0.id],
    )
    .await;
    assert_eq!(as_admin().await, "owner_changed");
    // 새 소유자는 본 판을 갈아 새로 맡긴다.
    let (s, b) = h
        .role(Method::PUT, &x.b.1, role(json!({ "seen": 1 })))
        .await;
    assert_eq!(
        (s, &b["role"]["stopped"], &b["role"]["grantedBy"]),
        (200, &Value::Null, &json!(x.b.0.id))
    );
}

#[tokio::test]
async fn deleting_the_agent_closes_its_role() {
    let Some(h) = here().await else { return };
    let x = &h.x;
    assert_eq!(h.role(Method::PUT, &x.a.1, role(json!({}))).await.0, 200);
    harkroom_server::core::agent_delete::remove_agent(&x.pool, &x.bot.id, "sd-a", Some(&x.a.0.id))
        .await
        .unwrap();
    let why: Option<String> = sqlx::query_scalar("select close_reason from agent_role")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert_eq!(why.as_deref(), Some("agent_deleted"));
}

/// 쓰기 역할은 `342_agent_role.sql` 머리에 적은 권한으로 돈다.
#[tokio::test]
async fn the_write_role_needs_only_the_listed_privileges() {
    let Ok(url) = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let rw = sqlx::PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&rw, agent_role::PRIVILEGES, &[])
        .await
        .unwrap();
    assert_eq!(missing, Vec::<String>::new());
}
