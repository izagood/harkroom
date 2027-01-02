//! 비밀 허락 정지 알림(`core/grant_pause.rs`)과 카드가 읽는 두 길(`core/grant_pause_read.rs`)을 라우트와 실제 스키마로 본다.
//! 쓰기는 정해 둔 GRANT 만 가진 역할로 돈다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
mod common;

use axum::http::Method;
use futures_util::{SinkExt, StreamExt};
use harkroom_server::auth::{Account, Auth, AuthPools, Via, hash_token};
use harkroom_server::core::events::Hub;
use harkroom_server::core::msg_post::{MESSAGE_POST_PRIVILEGES, PostState};
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::OperatorHub;
use harkroom_server::core::{
    agent_create, decide_owner_notice, exec_credential, grant_keep, grant_pause, grant_pause_read,
    secret_device, secret_grant_give, secrets_read, shared_instructions as si,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

type Headers<'a> = &'a [(&'a str, &'a str)];
const ALICE: Headers<'static> = &[("authorization", "Bearer gp-alice")];
const BOSS: Headers<'static> = &[("authorization", "Bearer gp-boss")];
const ROBOT: Headers<'static> = &[("authorization", "Bearer gp-robot")];

struct World {
    pool: PgPool,
    rw: PgPool,
    base: String,
    alice: String,
    boss: String,
}

impl World {
    async fn new() -> Option<Self> {
        Self::with(true).await
    }

    /// `notices` 가 거짓이면 알림을 켜지 않는다(시험마다 프로세스가 따로다).
    async fn with(notices: bool) -> Option<Self> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        let pool = PgPool::connect(&url).await.unwrap();
        let url = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").expect("write role");
        // 역할의 연결 상한(8)보다 작게 — 알림이 연결을 쥔 채 기다려 저장을 막으면 여기서 드러난다.
        let rw = sqlx::postgres::PgPoolOptions::new()
            .max_connections(4)
            .connect(&url)
            .await
            .unwrap();
        let need = [
            agent_create::AGENT_PATCH_PRIVILEGES,
            grant_keep::KEEP_PRIVILEGES,
            grant_pause::PAUSE_NOTICE_PRIVILEGES,
            decide_owner_notice::OWNER_NOTICE_PRIVILEGES,
            MESSAGE_POST_PRIVILEGES,
            secret_grant_give::SECRET_GRANT_GIVE_PRIVILEGES,
        ]
        .concat();
        let missing = harkroom_server::write::missing_in(&rw, &need, &[])
            .await
            .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        grant_keep::enable();
        si::enable_writes();
        if notices {
            grant_pause::enable(PostState {
                read: pool.clone(),
                write: rw.clone(),
                implicit_ok: false,
            });
        }
        let auth = || AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        };
        let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
        let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
        let patch = agent_create::AgentCreateState {
            pool: pool.clone(),
            write: None,
            patch_write: Some(rw.clone()),
            patch_rename: false,
            patch_disable: true,
            patch_codex_sandbox: false,
            trust: trust.clone(),
        };
        let secrets = secrets_read::SecretsReadState {
            read: pool.clone(),
            write: rw.clone(),
            trust: trust.clone(),
        };
        let hour = Duration::from_secs(3600);
        let core = OperatorCore::new(
            pool.clone(),
            pool.clone(),
            trust,
            Hub::new(),
            OperatorHub::new(),
            OpTiming {
                heartbeat: hour,
                last_seen_write: hour,
                revalidate: hour,
                cap_touch: hour,
                ..OpTiming::default()
            },
        );
        let paused = grant_pause_read::PausedState { read: pool.clone() };
        let app = agent_create::routes(patch, auth(), cors.clone())
            .router
            .merge(secret_grant_give::routes(secrets, auth(), cors.clone()).router)
            .merge(grant_pause_read::routes(paused, auth(), cors.clone()).router)
            .merge(router(core, auth(), cors));
        let base = format!("http://{}", common::serve(app).await);
        let mut ids = vec![];
        for (h, name, kind) in [
            ("gp-alice", "산들", "human"),
            ("gp-boss", "하늘", "human"),
            ("gp-robot", "robot", "agent"),
        ] {
            ids.push(
                one(
                    &pool,
                    "insert into account(handle, display_name, kind, login_id, role, is_admin) \
                     values ($1, $2, $3, case when $3 = 'human' then $1 end, 'admin', true) returning id::text",
                    &[h, name, kind],
                )
                .await,
            );
        }
        for (who, token) in [(&ids[0], "gp-alice"), (&ids[1], "gp-boss")] {
            one(
                &pool,
                "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day') returning 'ok'",
                &[&hash_token(token), who],
            )
            .await;
        }
        one(
            &pool,
            "insert into pat(token_hash, account_id, label) values ($1, $2::uuid, 't') returning 'ok'",
            &[&hash_token("gp-robot"), &ids[2]],
        )
        .await;
        Some(World {
            alice: ids[0].clone(),
            boss: ids[1].clone(),
            pool,
            rw,
            base,
        })
    }

    async fn agent(&self, handle: &str) -> String {
        let id = one(
            &self.pool,
            "insert into account(handle, display_name, kind, role) values ($1, $1, 'agent', 'member') returning id::text",
            &[handle],
        )
        .await;
        one(
            &self.pool,
            "insert into agent_config(account_id, owner_account_id, instructions) values ($1::uuid, $2::uuid, 'Old.') returning 'ok'",
            &[&id, &self.alice],
        )
        .await;
        id
    }

    /// (비밀 id, 허락 id).
    async fn grant(&self, owner: &str, agent: &str) -> (String, String) {
        let s = one(
            &self.pool,
            "insert into secret(name, kind, owner_account_id) values ('gp-hidden-' || gen_random_uuid(), 'text', $1::uuid) returning id::text",
            &[owner],
        )
        .await;
        let g = one(
            &self.pool,
            "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid) returning id::text",
            &[&s, agent, owner],
        )
        .await;
        (s, g)
    }

    async fn call(&self, m: Method, path: &str, who: Headers<'_>, body: &Value) -> (u16, Value) {
        let mut h = vec![("content-type", "application/json")];
        h.extend_from_slice(who);
        let (s, _, b) = common::send(&self.base, m, path, &h, &body.to_string()).await;
        (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    async fn patch(&self, agent: &str, who: Headers<'_>, body: &Value) {
        let path = format!("/accounts/agents/{agent}");
        let (s, v) = self.call(Method::PATCH, &path, who, body).await;
        assert_eq!(s, 200, "{v}");
    }

    async fn get(&self, path: &str, who: Headers<'_>) -> (u16, Value) {
        let (s, _, b) = common::send(&self.base, Method::GET, path, who, "").await;
        (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    /// 그 비밀 주인 앞의 카드들 — (글 id, 채널 id, 본문, `grantPause`), 오래된 것부터.
    async fn cards(&self, owner: &str) -> Vec<(String, String, String, Value)> {
        let rows: Vec<(String, String, String, String)> = sqlx::query_as(
            "select id::text, channel_id::text, body, (meta->'grantPause')::text from message \
              where kind = 'system' and meta->'grantPause'->>'ownerId' = $1 order by created_at",
        )
        .bind(owner)
        .fetch_all(&self.pool)
        .await
        .unwrap();
        rows.into_iter()
            .map(|(id, ch, body, m)| (id, ch, body, serde_json::from_str(&m).unwrap()))
            .collect()
    }

    /// 카드의 에이전트 줄이 모두 `n` 이 될 때까지 기다린다(알림은 요청 밖에서 돈다).
    async fn lines(&self, owner: &str, n: usize) -> Vec<(String, String, String, Value)> {
        for _ in 0..200 {
            let c = self.cards(owner).await;
            let have: usize = c
                .iter()
                .map(|c| c.3["items"].as_array().unwrap().len())
                .sum();
            if have >= n {
                assert_eq!(have, n);
                return c;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("no {n} lines for {owner}");
    }

    /// 알림이 안 섰는지 본다 — 돌고 있을 알림이 끝날 만큼 기다린 뒤.
    async fn quiet(&self) {
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(self.cards(&self.alice).await.is_empty());
        assert!(self.cards(&self.boss).await.is_empty());
    }

    /// 기기를 등록하고(`replaces` 면 옛 기기를 갈음한다) `agents` 를 돌릴 수 있다고 알린 채 붙어 있는다. (기기 id, 소켓).
    async fn device(&self, agents: &[&str], replaces: Option<&str>) -> (String, Ws) {
        let (s, rc) = self
            .call(Method::POST, "/operators/register-codes", ALICE, &json!({}))
            .await;
        assert_eq!(s, 200, "{rc}");
        let mut body = json!({ "code": rc["code"], "name": "gp-device" });
        if let Some(old) = replaces {
            body["replaces"] = json!(old);
        }
        let (s, c) = self
            .call(Method::POST, "/operators/claim", &[], &body)
            .await;
        assert_eq!(s, 200, "{c}");
        let mut req = format!("{}/operator", self.base.replace("http://", "ws://"))
            .into_client_request()
            .unwrap();
        let token = format!("Bearer {}", c["token"].as_str().unwrap());
        req.headers_mut()
            .insert("authorization", token.parse().unwrap());
        let mut ws = tokio_tungstenite::connect_async(req).await.unwrap().0;
        let hello = json!({ "type": "hello", "capabilities": { "agentIds": agents } });
        ws.send(Message::Text(hello.to_string().into()))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while let Some(m) = ws.next().await {
                if m.unwrap()
                    .to_text()
                    .is_ok_and(|t| t.contains("assign.synced"))
                {
                    return;
                }
            }
            panic!("socket ended");
        })
        .await
        .expect("synced within 10s");
        (c["operator"]["id"].as_str().unwrap().to_owned(), ws)
    }

    async fn assign(&self, agent: &str, op: &str) {
        let path = format!("/accounts/agents/{agent}/assignment");
        let body = json!({ "operatorId": op });
        let (s, v) = self.call(Method::PUT, &path, BOSS, &body).await;
        assert_eq!(s, 200, "{v}");
    }

    async fn bind(&self, grant: &str, op: &str) {
        one(
            &self.pool,
            "update secret_grant set operator_id = $2::uuid where id = $1::uuid returning 'ok'",
            &[grant, op],
        )
        .await;
    }

    async fn device_of(&self, grant: &str) -> String {
        let sql = "select operator_id::text from secret_grant where id = $1::uuid";
        one(&self.pool, sql, &[grant]).await
    }

    /// 확인 창이 읽는 줄.
    async fn row(&self, grant: &str) -> Value {
        let (s, v) = self
            .get(&format!("/secret-grants/mine?ids={grant}"), ALICE)
            .await;
        assert_eq!(s, 200, "{v}");
        v["grants"][0].clone()
    }

    async fn reapprove(&self, (secret, grant): &(String, String), seen: &Value) -> (u16, String) {
        let path = format!("/secrets/{secret}/grants/{grant}/reapprove");
        let body = json!({ "seenChangedAt": seen });
        let (s, v) = self.call(Method::POST, &path, ALICE, &body).await;
        let code = v["error"]["code"].as_str().unwrap_or_default().to_owned();
        (s, code)
    }

    async fn pushes(&self, message: &str) -> i64 {
        sqlx::query_scalar("select count(*) from event_outbox where event::text like '%message.created%' and event::text like '%' || $1 || '%'")
            .bind(message)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    fn account(&self, id: &str) -> Account {
        Account {
            id: id.into(),
            handle: "gp-alice".into(),
            display_name: "산들".into(),
            kind: "human".into(),
            is_admin: true,
            role: "admin".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }
}

/// 여러 에이전트가 이어서 멈추면 카드는 한 장이고, 새 글도 한 번뿐이다. 카드와 본문에 비밀 이름·지시문은 없다.
#[tokio::test]
async fn stops_in_a_row_share_one_card() {
    let Some(w) = World::new().await else { return };
    let mut bots = vec![];
    for i in 0..8 {
        let b = w.agent(&format!("gp-bot-{i}")).await;
        w.grant(&w.alice, &b).await;
        bots.push(b);
    }
    w.patch(&bots[0], BOSS, &json!({ "instructions": "Private text." }))
        .await;
    let first = w.lines(&w.alice, 1).await;
    let mut rest = vec![];
    for b in &bots[1..] {
        let body = json!({ "instructions": "Private text.", "workingDir": "/srv/w" });
        rest.push(async {
            let body = body;
            w.patch(b, BOSS, &body).await
        });
    }
    futures_util::future::join_all(rest).await;
    let cards = w.lines(&w.alice, 8).await;
    assert_eq!(cards.len(), 1);
    let (id, channel, body, p) = &cards[0];
    assert_eq!((id, channel), (&first[0].0, &first[0].1));
    assert!(
        body.contains("하늘이 내 에이전트 8개의 설정을 고쳐") && body.contains("외 6개"),
        "{body}"
    );
    let text = format!("{body}{p}");
    assert!(!text.contains("gp-hidden") && !text.contains("Private") && !text.contains("/srv"));
    assert_eq!(
        (&p["actorId"], &p["cause"], &p["token"]),
        (&json!(w.boss), &json!("definition"), &json!(false))
    );
    assert_eq!(
        p["items"][0],
        json!({ "agentId": bots[0], "fields": ["instructions"], "grants": p["items"][0]["grants"] })
    );
    assert_eq!(
        p["items"][1]["fields"],
        json!(["instructions", "workingDir"])
    );
    // 처음 멈춘 에이전트와 비밀 주인, 둘만 있는 DM 이다.
    let who: Vec<String> = sqlx::query_scalar(
        "select m.account_id::text from channel_member m join channel c on c.id = m.channel_id and c.kind = 'dm' \
          where m.channel_id = $1::uuid order by 1",
    )
    .bind(channel)
    .fetch_all(&w.pool)
    .await
    .unwrap();
    let mut want = vec![w.alice.clone(), bots[0].clone()];
    want.sort();
    assert_eq!(who, want);
    assert_eq!(w.pushes(id).await, 1);
    let jobs: i64 = sqlx::query_scalar("select count(*) from push_job where message_id = $1::uuid")
        .bind(id)
        .fetch_one(&w.pool)
        .await
        .unwrap();
    assert!(jobs <= 1, "{jobs}");

    // 마지막 정지에서 10분이 지나면 새 카드다.
    one(
        &w.pool,
        "update message set meta = jsonb_set(meta, '{grantPause,lastAt}', to_jsonb((now() - interval '11 minutes')::text)) where id = $1::uuid returning 'ok'",
        &[id],
    )
    .await;
    let late = w.agent("gp-late").await;
    w.grant(&w.alice, &late).await;
    w.patch(&late, BOSS, &json!({ "harness": "codex" })).await;
    assert_eq!(w.lines(&w.alice, 9).await.len(), 2);
}

/// 비밀 주인마다 따로 알리고, 새로 멈춘 것이 없으면 알리지 않는다. 끄기로 멈춘 것도 알리지 않는다.
#[tokio::test]
async fn owners_are_told_apart_and_nothing_new_is_silent() {
    let Some(w) = World::new().await else { return };
    let off = w.agent("gp-off").await;
    w.grant(&w.alice, &off).await;
    w.patch(&off, BOSS, &json!({ "disabled": true })).await;
    let bare = w.agent("gp-bare").await;
    w.patch(&bare, BOSS, &json!({ "instructions": "New." }))
        .await;
    // 이미 멈춘 것만 있는 에이전트를 또 고친다.
    w.patch(&off, BOSS, &json!({ "instructions": "New." }))
        .await;
    // 주인이 자기 에이전트를 고치면 자기 비밀은 남는다.
    let mine = w.agent("gp-mine").await;
    w.grant(&w.alice, &mine).await;
    w.patch(&mine, ALICE, &json!({ "instructions": "New." }))
        .await;
    w.quiet().await;

    let bot = w.agent("gp-two").await;
    let a = w.grant(&w.alice, &bot).await.1;
    let b = w.grant(&w.boss, &bot).await.1;
    w.patch(
        &bot,
        BOSS,
        &json!({ "mcpServers": [], "instructions": "Again." }),
    )
    .await;
    let ca = w.lines(&w.alice, 1).await;
    let cb = w.lines(&w.boss, 1).await;
    assert_eq!(ca[0].3["items"][0]["grants"][0]["id"], json!(a));
    assert_eq!(cb[0].3["items"][0]["grants"][0]["id"], json!(b));
    assert_ne!(ca[0].1, cb[0].1);
}

/// 소유자가 바뀌면 옛 주인에게 까닭만 말한다.
#[tokio::test]
async fn a_new_agent_owner_is_its_own_card() {
    let Some(w) = World::new().await else { return };
    let bot = w.agent("gp-moved").await;
    let g = w.grant(&w.alice, &bot).await.1;
    w.patch(&bot, ALICE, &json!({ "ownerAccountId": w.boss }))
        .await;
    let c = w.lines(&w.alice, 1).await;
    let p = &c[0].3;
    assert_eq!(p["cause"], "owner");
    assert_eq!(
        p["items"][0]["owner"],
        json!({ "from": w.alice, "to": w.boss })
    );
    assert!(c[0].2.ends_with("다시 허락할 수 없다"), "{}", c[0].2);
    let (s, v) = w.get(&format!("/secret-grants/mine?ids={g}"), ALICE).await;
    assert_eq!((s, &v["grants"][0]["agentOwnerId"]), (200, &json!(w.boss)));
}

/// 「쓰는 차례」의 새 하네스 줄로 트리거가 멈춘 것과, 실행 기기를 빼서 멈춘 것도 알린다.
#[tokio::test]
async fn line_and_device_stops_are_told() {
    let Some(w) = World::new().await else { return };
    let bot = w.agent("gp-line").await;
    w.grant(&w.alice, &bot).await;
    let op = one(
        &w.pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'gp', 'gp-op') returning id::text",
        &[&w.alice],
    )
    .await;
    one(
        &w.pool,
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid) returning 'ok'",
        &[&bot, &op, &w.alice],
    )
    .await;
    let line = one(
        &w.pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
         values ('gp-codex', 'pool', array['codex'], $1::uuid, 'codex', 'gp-pool', $2::uuid) returning id::text",
        &[&op, &w.alice],
    )
    .await;
    let me = w.account(&w.alice);
    let auth = Auth {
        account: Some(me.clone()),
        via: Some(Via::Session),
        ..Auth::default()
    };
    let added = exec_credential::allow_add_harness(&w.rw, &me, &auth, &bot, &line)
        .await
        .unwrap();
    assert_eq!(added.stopped.len(), 1);
    grant_pause::notify_line(&me, true, added.stopped);
    let c = w.lines(&w.alice, 1).await;
    assert_eq!(
        (&c[0].3["cause"], &c[0].3["items"][0]["fields"]),
        (&json!("line"), &json!(["harnesses"]))
    );

    // 기기 — 정지 문장과 기록·id 모으기를 한 트랜잭션으로.
    let dev = w.agent("gp-dev").await;
    let g = w.grant(&w.alice, &dev).await.1;
    let kept = w.grant(&w.alice, &dev).await.1;
    one(
        &w.pool,
        "update secret_grant set operator_id = $2::uuid where id = $1::uuid returning 'ok'",
        &[&g, &op],
    )
    .await;
    let mut tx = w.rw.begin().await.unwrap();
    sqlx::query(secret_device::SUSPEND_ON_REMOVE_SQL)
        .bind(&dev)
        .bind(&op)
        .execute(&mut *tx)
        .await
        .unwrap();
    let ids = grant_pause::stopped_in(&mut tx, &dev, "allow_removed").await;
    assert_eq!(ids, std::slice::from_ref(&g));
    let who = grant_pause::DeviceActor {
        id: &w.boss,
        handle: Some("gp-boss"),
        ip: None,
    };
    grant_pause::device_audit(&mut tx, who, &dev, "allow_removed", false).await;
    tx.commit().await.unwrap();
    grant_pause::notify_device(&w.boss, true, ids);
    let c = w.lines(&w.alice, 2).await;
    assert_eq!(
        (c.len(), &c[1].3["cause"], &c[1].3["actorId"]),
        (2, &json!("device"), &json!(w.boss))
    );
    // 확인 창이 고친 사람을 읽고, 그 시각으로 다시 허락한다.
    let (_, v) = w
        .get(&format!("/secret-grants/mine?ids={g},{kept}"), ALICE)
        .await;
    let row = v["grants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == json!(g))
        .unwrap()
        .clone();
    assert_eq!(
        (&row["changes"][0]["actorId"], &row["changes"][0]["fields"]),
        (&json!(w.boss), &json!(["operator"]))
    );
    assert_eq!(row["lastChangedAt"], row["changes"][0]["at"]);
}

fn records(row: &Value) -> usize {
    row["changes"].as_array().unwrap().len()
}

/// 배정 기기가 바뀔 때마다 기록이 남아, 다시 허락은 지금 기기를 본 시각으로만 된다. 새로 멈춘 것이 없으면 알리지 않는다.
#[tokio::test]
async fn every_assignment_change_is_recorded_while_paused() {
    let Some(w) = World::new().await else { return };
    let bot = w.agent("gp-assign").await;
    let g = w.grant(&w.alice, &bot).await;
    let (a, _wa) = w.device(&[&bot], None).await;
    let (b, _wb) = w.device(&[&bot], None).await;
    let (c, _wc) = w.device(&[&bot], None).await;
    w.assign(&bot, &a).await;
    w.bind(&g.1, &a).await;

    w.assign(&bot, &b).await;
    let card = w.lines(&w.alice, 1).await;
    let first = w.row(&g.1).await;
    assert_eq!(
        (
            records(&first),
            &first["changes"][0]["actorId"],
            &first["changes"][0]["fields"]
        ),
        (1, &json!(w.boss), &json!(["operator"]))
    );
    // 같은 기기로 다시 배정한 것은 바뀐 것이 아니다.
    w.assign(&bot, &b).await;
    assert_eq!(records(&w.row(&g.1).await), 1);

    tokio::time::sleep(Duration::from_millis(5)).await;
    w.assign(&bot, &c).await;
    let second = w.row(&g.1).await;
    assert_eq!(records(&second), 2);
    assert_eq!(
        w.reapprove(&g, &first["lastChangedAt"]).await,
        (409, "changed_since".into())
    );

    assert_eq!(second["deviceState"], json!("elsewhere"));

    // 배정을 거두었다가 다른 기기에 준 것도 바뀐 것이다.
    let path = format!("/accounts/agents/{bot}/assignment");
    let (s, _) = w.call(Method::DELETE, &path, BOSS, &json!({})).await;
    assert_eq!(s, 204);
    assert_eq!(w.row(&g.1).await["deviceState"], json!("unassigned"));
    tokio::time::sleep(Duration::from_millis(5)).await;
    w.assign(&bot, &b).await;
    assert_eq!(
        w.reapprove(&g, &second["lastChangedAt"]).await,
        (409, "changed_since".into())
    );
    let now = w.row(&g.1).await;
    assert!(!now["suspendedAt"].is_null());

    // 카드는 처음 멈춘 것 하나 그대로다.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(w.cards(&w.alice).await, card);
    // 허락의 기기는 그대로다 — 그 기기에서 돌지 않는 동안은 다시 켜지 않고, 돌아오면 켠다.
    assert_eq!(
        w.reapprove(&g, &now["lastChangedAt"]).await,
        (409, "operator_not_allowed".into())
    );
    w.assign(&bot, &a).await;
    let back = w.row(&g.1).await;
    assert_eq!(back["deviceState"], json!("runs"));
    assert_eq!(w.reapprove(&g, &back["lastChangedAt"]).await.0, 200);
    assert_eq!(w.device_of(&g.1).await, a);
}

/// 기본 기기가 아닌 기기를 고른 허락도 그 기기로 다시 켠다.
#[tokio::test]
async fn reapproving_keeps_the_chosen_device() {
    use harkroom_server::core::{device_allow, gate_shadow, secret_device};
    let Some(w) = World::new().await else { return };
    device_allow::enable(w.pool.clone());
    device_allow::enable_manage();
    gate_shadow::enable(w.pool.clone(), true);
    secret_device::enable(secret_device::Mode::On);
    let bot = w.agent("gp-chosen").await;
    let g = w.grant(&w.alice, &bot).await;
    let (a, _wa) = w.device(&[&bot], None).await;
    let (b, _wb) = w.device(&[&bot], None).await;
    w.assign(&bot, &a).await;
    let allow = "insert into agent_operator_allow (agent_id, operator_id, added_by) values ($1::uuid, $2::uuid, $3::uuid) on conflict do nothing returning 'ok'";
    one(&w.pool, allow, &[&bot, &b, &w.alice]).await;
    w.bind(&g.1, &b).await;
    let pause = "update secret_grant set suspended_at = now(), suspend_reason = 'definition_changed' where id = $1::uuid returning 'ok'";
    one(&w.pool, pause, &[&g.1]).await;
    let row = w.row(&g.1).await;
    assert_eq!(row["deviceState"], json!("runs"));
    let seen = row["lastChangedAt"].clone();
    assert_eq!(w.reapprove(&g, &seen).await.0, 200);
    assert_eq!(w.device_of(&g.1).await, b);

    // 더한 기기에서 빠지면 다시 켜지지 않는다.
    one(&w.pool, pause, &[&g.1]).await;
    let drop = "delete from agent_operator_allow where agent_id = $1::uuid and operator_id = $2::uuid returning 'ok'";
    one(&w.pool, drop, &[&bot, &b]).await;
    let row = w.row(&g.1).await;
    assert_eq!(row["deviceState"], json!("elsewhere"));
    let seen = row["lastChangedAt"].clone();
    assert_eq!(
        w.reapprove(&g, &seen).await,
        (409, "operator_not_allowed".into())
    );
    assert_eq!(w.device_of(&g.1).await, b);
}

/// 도는 기기를 줄에서 정하면 배정이 없어도 다시 켜고, 로그인만 풀린 것은 그 기기에서 돌지 않는 것과 다르게 답한다.
/// 카드가 읽는 값은 늘 다시 승인의 답과 같다.
#[tokio::test]
async fn the_device_state_follows_the_lines() {
    let Some(w) = World::new().await else { return };
    harkroom_server::core::run_device::enable(w.pool.clone());
    let bot = w.agent("gp-lines").await;
    let g = w.grant(&w.alice, &bot).await;
    let (a, _wa) = w.device(&[&bot], None).await;
    w.bind(&g.1, &a).await;
    let line = one(
        &w.pool,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('gp-pool', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'gp-pool') returning id::text",
        &[&a],
    )
    .await;
    for (sql, args) in [
        (
            "insert into credential_presence (credential_id, operator_id) values ($1::uuid, $2::uuid) returning 'ok'",
            [line.as_str(), a.as_str()],
        ),
        (
            "insert into agent_exec_credential (agent_id, credential_id, added_by) \
             select g.account_id, $1::uuid, g.owner_account_id from agent_config g where g.account_id = $2::uuid returning 'ok'",
            [line.as_str(), bot.as_str()],
        ),
        (
            "insert into agent_exec_credential_set (agent_id) select a.id from account a \
              where a.id = $2::uuid and $1 <> '' on conflict do nothing returning 'ok'",
            [line.as_str(), bot.as_str()],
        ),
    ] {
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
        for x in args {
            q = q.bind(x);
        }
        q.execute(&w.pool).await.unwrap();
    }
    let pause = "update secret_grant set suspended_at = now(), suspend_reason = 'definition_changed' where id = $1::uuid returning 'ok'";
    let usable = "update credential_presence set usable = $2::int where credential_id = $1::uuid returning 'ok'";
    let gone = "delete from agent_exec_credential where credential_id = $1::uuid and $2 = '' returning 'ok'";
    for (sql, arg, state, answer) in [
        (usable, "1", "runs", (200, "")),
        (usable, "0", "signed_out", (409, "device_signed_out")),
        (usable, "2", "runs", (200, "")),
        (gone, "", "elsewhere", (409, "operator_not_allowed")),
    ] {
        one(&w.pool, sql, &[&line, arg]).await;
        one(&w.pool, pause, &[&g.1]).await;
        let row = w.row(&g.1).await;
        assert_eq!(
            (&row["deviceState"], &row["assignedOperatorId"]),
            (&json!(state), &Value::Null)
        );
        let (s, code) = w.reapprove(&g, &row["lastChangedAt"]).await;
        assert_eq!((s, code.as_str()), answer, "{state}");
    }
    assert_eq!(w.device_of(&g.1).await, a);
}

/// 기기 등록을 갈음해 배정이 옮겨질 때도 같다.
#[tokio::test]
async fn every_registration_replacement_is_recorded_while_paused() {
    let Some(w) = World::new().await else { return };
    let bot = w.agent("gp-replace").await;
    let g = w.grant(&w.alice, &bot).await;
    let (a, _wa) = w.device(&[&bot], None).await;
    w.assign(&bot, &a).await;
    w.bind(&g.1, &a).await;
    let (b, _wb) = w.device(&[&bot], Some(&a)).await;
    let card = w.lines(&w.alice, 1).await;
    let first = w.row(&g.1).await;
    assert_eq!(
        (records(&first), &first["assignedOperatorId"]),
        (1, &json!(b))
    );
    tokio::time::sleep(Duration::from_millis(5)).await;
    let (c, _wc) = w.device(&[&bot], Some(&b)).await;
    let now = w.row(&g.1).await;
    assert_eq!((records(&now), &now["assignedOperatorId"]), (2, &json!(c)));
    assert_eq!(
        w.reapprove(&g, &first["lastChangedAt"]).await,
        (409, "changed_since".into())
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(w.cards(&w.alice).await, card);
    // 허락의 기기는 갈음돼 사라졌다 — 거두고 다시 준다.
    assert_eq!(
        w.reapprove(&g, &now["lastChangedAt"]).await,
        (409, "operator_not_allowed".into())
    );
}

/// 기록은 알림 스위치와 상관없다. 멈춘 허락이 없으면 남기지 않는다.
#[tokio::test]
async fn device_records_do_not_need_the_notice_switch() {
    let Some(w) = World::with(false).await else {
        return;
    };
    let bot = w.agent("gp-switch").await;
    let g = w.grant(&w.alice, &bot).await;
    let (a, _wa) = w.device(&[&bot], None).await;
    let (b, _wb) = w.device(&[&bot], None).await;
    w.assign(&bot, &a).await;
    w.assign(&bot, &b).await;
    let none = "select count(*)::text from audit_log where action = 'secret.grant.suspended' and target = $1";
    assert_eq!(one(&w.pool, none, &[&bot]).await, "0");

    w.bind(&g.1, &b).await;
    w.assign(&bot, &a).await;
    let first = w.row(&g.1).await;
    assert_eq!(records(&first), 1);
    let n = "select detail->>'suspended' from audit_log where action = 'secret.grant.suspended' and target = $1 order by id desc limit 1";
    assert_eq!(one(&w.pool, n, &[&bot]).await, "1");
    tokio::time::sleep(Duration::from_millis(5)).await;
    let (_c, _wc) = w.device(&[&bot], Some(&a)).await;
    assert_eq!(one(&w.pool, n, &[&bot]).await, "0");
    assert_eq!(
        w.reapprove(&g, &first["lastChangedAt"]).await,
        (409, "changed_since".into())
    );
    w.quiet().await;
}

/// 비밀 주인 한 명의 알림을 쓰지 못해도 나머지 주인에게는 간다.
#[tokio::test]
async fn one_failed_owner_does_not_silence_the_rest() {
    let Some(w) = World::new().await else { return };
    // 보내는 순서는 비밀 주인 id 순이다 — 앞사람이 실패하게 한다.
    let (first, rest) = if w.alice < w.boss {
        (&w.alice, &w.boss)
    } else {
        (&w.boss, &w.alice)
    };
    let sql = format!(
        "create function gp_fail() returns trigger language plpgsql as $$ begin raise exception 'gp'; end $$; \
         create trigger gp_fail before insert on message for each row \
         when (new.meta->'grantPause'->>'ownerId' = '{first}') execute function gp_fail()"
    );
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&w.pool)
        .await
        .unwrap();
    let third = one(
        &w.pool,
        "insert into account(handle, display_name, kind, login_id, role) values ('gp-carol', '바다', 'human', 'gp-carol', 'member') returning id::text",
        &[],
    )
    .await;
    let bot = w.agent("gp-fanout").await;
    w.grant(first, &bot).await;
    w.grant(rest, &bot).await;
    // 고친 이의 에이전트가 아니라서 둘 다 멈춘다.
    one(
        &w.pool,
        "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid returning 'ok'",
        &[&bot, &third],
    )
    .await;
    w.patch(&bot, BOSS, &json!({ "instructions": "New." }))
        .await;
    w.lines(rest, 1).await;
    assert!(w.cards(first).await.is_empty());
}

/// 묶음 카드: 허락마다 따로 판정한다. 하나는 되고, 본 뒤 또 바뀐 것과 꺼진 것은 멈춘 채 남는다. 카드에 없는 허락은 그대로다.
#[tokio::test]
async fn a_bundle_can_fail_in_part() {
    let Some(w) = World::new().await else { return };
    let mut all = vec![];
    for n in ["ok", "changed", "off"] {
        let b = w.agent(&format!("gp-part-{n}")).await;
        let g = w.grant(&w.alice, &b).await;
        w.patch(&b, BOSS, &json!({ "instructions": "New." })).await;
        all.push((b, g));
    }
    w.lines(&w.alice, 3).await;
    let later = w.grant(&w.alice, &all[0].0).await;
    let ids = all
        .iter()
        .map(|a| a.1.1.as_str())
        .collect::<Vec<_>>()
        .join(",");
    let path = format!("/secret-grants/mine?ids={ids}");
    let (_, seen) = w.get(&path, ALICE).await;
    let seen_at = |g: &str| {
        let rows = seen["grants"].as_array().unwrap();
        rows.iter().find(|r| r["id"] == g).unwrap()["lastChangedAt"].clone()
    };
    tokio::time::sleep(Duration::from_millis(5)).await;
    w.patch(&all[1].0, BOSS, &json!({ "harness": "codex" }))
        .await;
    w.patch(&all[2].0, BOSS, &json!({ "disabled": true })).await;
    let mut got = vec![];
    for (_, (s, g)) in &all {
        let p = format!("/secrets/{s}/grants/{g}/reapprove");
        let body = json!({ "seenChangedAt": seen_at(g) });
        let (st, v) = w.call(Method::POST, &p, ALICE, &body).await;
        got.push((
            st,
            v["error"]["code"].as_str().unwrap_or_default().to_owned(),
        ));
    }
    assert_eq!(
        got,
        [
            (200, String::new()),
            (409, "changed_since".into()),
            (409, "agent_disabled".into())
        ]
    );
    let (_, now) = w.get(&path, ALICE).await;
    let paused = |g: &str| {
        let rows = now["grants"].as_array().unwrap();
        !rows.iter().find(|r| r["id"] == g).unwrap()["suspendedAt"].is_null()
    };
    assert!(!paused(&all[0].1.1) && paused(&all[1].1.1) && paused(&all[2].1.1));
    // 또 바뀐 것은 새 기록이 앞에 온다.
    let changed = now["grants"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == json!(all[1].1.1))
        .unwrap();
    assert_eq!(changed["changes"][0]["fields"], json!(["harness"]));
    assert_eq!(changed["changes"].as_array().unwrap().len(), 2);
    assert_eq!(
        one(
            &w.pool,
            "select (suspended_at is null)::text from secret_grant where id = $1::uuid",
            &[&later.1]
        )
        .await,
        "true"
    );
}

/// 두 읽기는 사람의 로그인 세션만 받고, 비밀 주인이 아닌 사람에게는 누가 풀 수 있는지만 준다.
#[tokio::test]
async fn reads_show_details_to_the_secret_owner_only() {
    let Some(w) = World::new().await else { return };
    let bot = w.agent("gp-read").await;
    let g = w.grant(&w.alice, &bot).await.1;
    let agent = format!("/accounts/agents/{bot}/paused-grants");
    let mine = format!("/secret-grants/mine?ids={g}");
    let (_, v) = w.get(&agent, ALICE).await;
    assert_eq!(
        (&v["grants"], &v["owners"], &v["given"]["by"]),
        (&json!([]), &json!([]), &json!(w.alice))
    );
    w.patch(&bot, BOSS, &json!({ "instructions": "New." }))
        .await;
    let (s, v) = w.get(&agent, ALICE).await;
    assert_eq!(
        (s, &v["owners"], &v["grants"][0]["id"]),
        (200, &json!([w.alice]), &json!(g))
    );
    assert_eq!(v["grants"][0]["changes"][0]["actorId"], json!(w.boss));
    // 관리자라도 남의 비밀은 보지 못한다.
    let (s, v) = w.get(&agent, BOSS).await;
    assert_eq!(
        (s, &v["owners"], &v["grants"], &v["given"]),
        (200, &json!([w.alice]), &json!([]), &Value::Null)
    );
    assert!(!v.to_string().contains("gp-hidden") && !v.to_string().contains("instructions"));
    assert_eq!(w.get(&mine, BOSS).await, (200, json!({ "grants": [] })));
    for p in [&agent, &mine] {
        assert_eq!(w.get(p, ROBOT).await.0, 403, "{p}");
        assert_eq!(w.get(p, &[]).await.0, 401, "{p}");
    }
    assert_eq!(w.get("/secret-grants/mine?ids=x", ALICE).await.0, 400);
}
