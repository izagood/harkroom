//! 턴이 돌 기기 고르기(migration 355)를 실제 Postgres 로 본다 — 임대·폴·깨움 예약이 정한 기기로만 간다.
//! 스위치는 프로세스 전역이다 — 시험마다 프로세스와 DB 가 따로라야 한다(`scripts/db-tests.sh`).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::device_pick::{self as dp, Call, Gate, Place, Pref, Refusal};
use harkroom_server::core::turn_lease::{Issue, issue};
use harkroom_server::core::{run_device, switches};
use harkroom_server::loops::wake as wake_loop;
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

struct X {
    pool: PgPool,
    write: PgPool,
    owner: String,
    other: String,
    bot: String,
    ch: String,
    /// 주인의 기기 둘과 남의 기기 하나.
    a: String,
    b: String,
    foreign: String,
}

impl X {
    async fn call(&self, root: Option<&str>) -> String {
        let m: String = sqlx::query_scalar(
            "insert into message(channel_id, author_id, body, kind, thread_root_id) \
             values ($1::uuid, $2::uuid, 'hi', 'user', $3::uuid) returning id::text",
        )
        .bind(&self.ch)
        .bind(&self.owner)
        .bind(root)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        run(
            &self.pool,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
             values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
            &[&self.bot, &m],
        )
        .await;
        m
    }

    async fn pick(&self, message: &str, devices: &[&str], hold: Option<&str>) {
        let list: Vec<String> = devices.iter().map(|s| s.to_string()).collect();
        let mut c = self.write.acquire().await.unwrap();
        dp::write(
            &mut c,
            &self.bot,
            message,
            &list,
            &self.owner,
            &self.bot,
            hold,
        )
        .await
        .unwrap();
    }

    async fn gate(&self, root: &str, call: Call<'_>, op: &str) -> Gate {
        let mut c = self.write.acquire().await.unwrap();
        dp::gate(&mut c, Place::Lease, &self.bot, root, call, op)
            .await
            .unwrap()
    }

    async fn prefer(&self, thread: Option<&str>, device: Option<(&str, bool)>) {
        let pick = device.map(|(d, only)| Pref {
            device: d.into(),
            only,
        });
        assert!(
            dp::set_pref(&self.write, &self.owner, &self.bot, thread, pick.as_ref())
                .await
                .unwrap()
        );
    }

    async fn live(&self, op: &str, on: bool) {
        let sql = if on {
            "update operator set last_seen_at = now() where id = $1::uuid"
        } else {
            "update operator set last_seen_at = now() - interval '1 hour' where id = $1::uuid"
        };
        run(&self.pool, sql, &[op]).await;
    }

    async fn switch(&self, value: &str) {
        run(&self.pool, "insert into switch_value (key, scope, value) values ('HARKROOM_DEVICE_PICK', 'all', $1) on conflict (key, scope) do update set value = excluded.value", &[value]).await;
        switches::reload(&self.pool).await.unwrap();
    }

    async fn check(&self, list: &[&str]) -> Result<Vec<String>, Refusal> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        dp::check(&self.write, &self.bot, None, &list)
            .await
            .unwrap()
    }
}

async fn setup() -> Option<X> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    // 고르기 쓰기는 운영 역할로 돌린다 — 권한이 빠지면 여기서 걸린다.
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => PgPool::connect(&w).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let missing = harkroom_server::write::missing_in(&write, dp::DEVICE_PICK_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    run_device::enable(pool.clone());
    dp::enable();
    let p = &pool;
    let human = |h: &'static str| async move {
        one(p, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &[h]).await
    };
    let owner = human("dp-owner").await;
    let other = human("dp-other").await;
    let bot = one(p, "insert into account(handle, display_name, kind) values ('dp-bot', 'dp-bot', 'agent') returning id::text", &[]).await;
    run(
        p,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    let ch = one(
        p,
        "insert into channel(name, kind) values ('dp', 'standard') returning id::text",
        &[],
    )
    .await;
    let mut ops = vec![];
    for (who, name) in [(&owner, "dp-a"), (&owner, "dp-b"), (&other, "dp-c")] {
        ops.push(
            one(
                p,
                "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
                 values ($1::uuid, $2, $2, now()) returning id::text",
                &[who, name],
            )
            .await,
        );
    }
    // 두 기기에 다 있는 풀 줄 하나 — 도는 기기는 줄에서 정해진다.
    let line = one(
        p,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('dp-pool', 'pool', '{claude-code}', $1::uuid, 'claude-code', 'dp') returning id::text",
        &[&ops[0]],
    )
    .await;
    for op in &ops[..2] {
        run(p, "insert into credential_presence(credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 1, 1)", &[&line, op]).await;
    }
    run(
        p,
        "insert into agent_exec_credential(agent_id, credential_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&bot, &line, &owner],
    )
    .await;
    let foreign = ops.pop().unwrap();
    let b = ops.pop().unwrap();
    let a = ops.pop().unwrap();
    let x = X {
        pool,
        write,
        owner,
        other,
        bot,
        ch,
        a,
        b,
        foreign,
    };
    x.switch("on").await;
    Some(x)
}

const FREE: Gate = Gate::Go { pinned: false };
const HERE: Gate = Gate::Go { pinned: true };

#[tokio::test]
async fn a_written_list_goes_to_the_first_live_device_only() {
    let Some(x) = setup().await else { return };
    let m = x.call(None).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, FREE);
    x.pick(&m, &[&x.b, &x.a], None).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.b).await, HERE);
    assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, Gate::NotHere);
    // 부른 글을 모르는 물음도 같은 답이다.
    assert_eq!(x.gate(&m, Call::Waiting, &x.a).await, Gate::NotHere);
    // 앞 기기가 꺼지면 다음 기기다.
    x.live(&x.b, false).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, HERE);
    // 주인이 바뀌면 앞 주인이 시킨 목록은 누구에게도 가지 않는다.
    run(
        &x.pool,
        "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid",
        &[&x.bot, &x.other],
    )
    .await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, Gate::NotHere);
}

#[tokio::test]
async fn the_lease_goes_only_to_the_picked_device() {
    let Some(x) = setup().await else { return };
    let m = x.call(None).await;
    x.pick(&m, &[&x.b], None).await;
    let refused = issue(&x.pool, &x.bot, &x.a, &m, None).await.unwrap();
    assert!(
        matches!(&refused, Issue::NoClaim { refused, .. } if refused.other_live),
        "{refused:?}"
    );
    let none = one(
        &x.pool,
        "select count(*)::text from secret_turn_lease where agent_id = $1::uuid",
        &[&x.bot],
    )
    .await;
    assert_eq!(none, "0", "거절은 임대를 남기지 않는다");
    let ok = issue(&x.pool, &x.bot, &x.b, &m, None).await.unwrap();
    assert!(matches!(ok, Issue::Ok(_)), "{ok:?}");
}

#[tokio::test]
async fn settings_of_the_owner_apply_and_only_here_never_leaves() {
    let Some(x) = setup().await else { return };
    let m = x.call(None).await;
    x.prefer(None, Some((&x.a, false))).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, HERE);
    assert_eq!(x.gate(&m, Call::Message(&m), &x.b).await, Gate::NotHere);
    x.live(&x.a, false).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.b).await, FREE);
    x.prefer(None, Some((&x.a, true))).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.b).await, Gate::NotHere);
    x.live(&x.a, true).await;
    x.prefer(Some(&m), Some((&x.b, true))).await;
    for op in [&x.a, &x.b] {
        assert_eq!(x.gate(&m, Call::Message(&m), op).await, Gate::NotHere);
    }
    x.prefer(None, None).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.b).await, HERE);
    // 주인이 아니면 바꾸지 못한다.
    let p = Pref {
        device: x.a.clone(),
        only: false,
    };
    assert!(
        !dp::set_pref(&x.write, &x.other, &x.bot, None, Some(&p))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn a_list_is_checked_before_the_call_is_made() {
    let Some(x) = setup().await else { return };
    assert_eq!(
        x.check(&[&x.b, &x.a, &x.b]).await,
        Ok(vec![x.b.clone(), x.a.clone()])
    );
    let missing = "99999999-9999-4999-8999-999999999999";
    for bad in [missing, x.foreign.as_str()] {
        assert_eq!(x.check(&[&x.a, bad]).await, Err(Refusal::Unavailable));
    }
    run(
        &x.pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&x.b],
    )
    .await;
    assert_eq!(x.check(&[&x.b]).await, Err(Refusal::Unavailable));
    x.live(&x.a, false).await;
    assert_eq!(x.check(&[&x.a]).await.unwrap_err().code(), "devices_off");
}

#[tokio::test]
async fn off_and_shadow_change_nothing() {
    let Some(x) = setup().await else { return };
    let m = x.call(None).await;
    x.pick(&m, &[&x.b], None).await;
    for value in ["off", "shadow"] {
        x.switch(value).await;
        assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, FREE, "{value}");
    }
}

#[tokio::test]
async fn polls_hide_calls_of_other_devices() {
    let Some(x) = setup().await else { return };
    let (m, free) = (x.call(None).await, x.call(None).await);
    x.pick(&m, &[&x.b], None).await;
    let ids = [m.clone(), free.clone()];
    let hidden = |op: Option<String>| {
        let (x, ids) = (&x, &ids);
        async move {
            dp::poll_hidden(&x.write, &x.bot, ids, op.as_deref())
                .await
                .unwrap()
        }
    };
    assert!(hidden(Some(x.b.clone())).await.is_empty());
    for op in [Some(x.a.clone()), None] {
        assert_eq!(
            hidden(op).await.into_iter().collect::<Vec<_>>(),
            std::slice::from_ref(&m)
        );
    }
}

/// 옮기는 예약 — 임대가 정상으로 끝나야 울린다. 만료로 끝나면 접힌다.
#[tokio::test]
async fn a_move_fires_only_after_a_normal_end() {
    let Some(x) = setup().await else { return };
    for normal in [true, false] {
        let m = x.call(None).await;
        let Issue::Ok(lease) = issue(&x.pool, &x.bot, &x.a, &m, None).await.unwrap() else {
            panic!("no lease");
        };
        let line = one(
            &x.pool,
            "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
             values ($1::uuid, $2::uuid, 'go', 'user', $3::uuid, '{\"kind\":\"wake\",\"wake\":{}}') returning id::text",
            &[&x.ch, &x.bot, &m],
        )
        .await;
        run(&x.pool, "insert into agent_wake(account_id, channel_id, message_id, wake_at) values ($1::uuid, $2::uuid, $3::uuid, now())", &[&x.bot, &x.ch, &line]).await;
        x.pick(&line, &[&x.b], Some(&lease.lease_id)).await;
        let state = || async {
            one(&x.pool, "select case when fired_at is not null then 'fired' when canceled_at is not null then 'canceled' else 'waiting' end from agent_wake where message_id = $1::uuid", &[&line]).await
        };
        wake_loop::sweep(&x.pool).await.unwrap();
        assert_eq!(state().await, "waiting");
        if normal {
            run(
                &x.pool,
                "update secret_turn_lease set ended_at = now() where id = $1::uuid",
                &[&lease.lease_id],
            )
            .await;
            dp::lease_ended(&x.write, &lease.lease_id, &x.bot).await;
        } else {
            run(
                &x.pool,
                "update secret_turn_lease set expires_at = now() - interval '1 second' where id = $1::uuid",
                &[&lease.lease_id],
            )
            .await;
        }
        wake_loop::sweep(&x.pool).await.unwrap();
        assert_eq!(state().await, if normal { "fired" } else { "canceled" });
    }
}

// ── 도구와 라우트 ──

mod common;

use harkroom_server::auth::{Account, AuthPools, hash_token};
use harkroom_server::core::mcp::{device_list, msg_post::answer_call, turn_wake};
use harkroom_server::core::msg_post::{PostState, RestState, routes};
use harkroom_server::core::wake_origin;
use serde_json::{Value, json};

/// 도구 답의 본문(JSON). 오류면 `{ "error": … }` 다.
fn said(out: &str) -> Value {
    let v: Value = serde_json::from_str(out).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn code(out: &str) -> String {
    said(out)["error"]["code"].as_str().unwrap_or("").to_owned()
}

impl X {
    fn st(&self) -> PostState {
        PostState {
            read: self.pool.clone(),
            write: self.pool.clone(),
            implicit_ok: true,
        }
    }

    async fn me(&self, id: &str) -> Account {
        let handle = one(
            &self.pool,
            "select handle from account where id = $1::uuid",
            &[id],
        )
        .await;
        Account {
            id: id.into(),
            handle: handle.clone(),
            display_name: handle,
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "online".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }

    /// 같은 주인의 다른 에이전트 — 같은 줄로 두 기기에서 돈다.
    async fn second(&self, handle: &str, owner: &str) -> String {
        let id = one(&self.pool, "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", &[handle]).await;
        run(&self.pool, "insert into agent_config(account_id, owner_account_id, invoke_scope) values ($1::uuid, $2::uuid, 'community')", &[&id, owner]).await;
        run(&self.pool, "insert into agent_exec_credential(agent_id, credential_id, added_by) select $1::uuid, credential_id, added_by from agent_exec_credential where agent_id = $2::uuid", &[&id, &self.bot]).await;
        self.online(&id).await;
        id
    }

    async fn online(&self, id: &str) {
        run(&self.pool, "insert into agent_presence(account_id, expires_at) values ($1::uuid, now() + interval '5 minutes')", &[id]).await;
    }

    async fn token(&self, account: &str, token: &str) {
        run(&self.pool, "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')", &[&hash_token(token), account]).await;
    }

    /// 사람이 실제 길(`POST /channels/{id}/messages`)로 봇을 부른다.
    async fn post(&self, token: &str, root: Option<&str>) -> String {
        let rest = routes(
            RestState {
                post: self.st(),
                models: false,
                chat_decide: false,
                chat: None,
            },
            AuthPools {
                read: self.pool.clone(),
                write: Some(self.pool.clone()),
            },
            std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        let base = format!("http://{}", common::serve(rest.router).await);
        let mut body = json!({ "body": "@dp-bot go" });
        if let Some(r) = root {
            body["threadRootId"] = json!(r);
        }
        let bearer = format!("Bearer {token}");
        let (s, _, b) = common::send(
            &base,
            axum::http::Method::POST,
            &format!("/channels/{}/messages", self.ch),
            &[
                ("authorization", bearer.as_str()),
                ("content-type", "application/json"),
            ],
            &body.to_string(),
        )
        .await;
        assert_eq!(s.as_u16(), 201, "{b}");
        serde_json::from_str::<Value>(&b).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    async fn lease(&self, op: &str, cause: &str) -> String {
        match issue(&self.pool, &self.bot, op, cause, None).await.unwrap() {
            Issue::Ok(l) => l.lease_id,
            other => panic!("no lease: {other:?}"),
        }
    }

    async fn end(&self, lease: &str) {
        run(
            &self.pool,
            "update secret_turn_lease set ended_at = now() where id = $1::uuid",
            &[lease],
        )
        .await;
        dp::lease_ended(&self.write, lease, &self.bot).await;
    }

    async fn count(&self, sql: &str) -> String {
        one(&self.pool, sql, &[]).await
    }
}

/// 실제 길로 부를 수 있게 한다 — 사람 둘의 세션과 봇의 접속·호출 범위.
async fn people(x: &X) {
    wake_origin::enable();
    harkroom_server::core::principal_shadow::enable();
    x.token(&x.owner, "dp-owner-token").await;
    x.token(&x.other, "dp-other-token").await;
    run(
        &x.pool,
        "update agent_config set invoke_scope = 'community' where account_id = $1::uuid",
        &[&x.bot],
    )
    .await;
    run(
        &x.pool,
        "update channel set visibility = 'public' where id = $1::uuid",
        &[&x.ch],
    )
    .await;
    x.online(&x.bot).await;
}

const PICKS: &str = "select count(*)::text from turn_device_pick";
const AUDITS: &str = "select count(*)::text from audit_log where action = 'device.pick'";

#[tokio::test]
async fn a_call_carries_its_devices_only_when_the_owner_asked() {
    let Some(x) = setup().await else { return };
    people(&x).await;
    let to = x.second("dp-two", &x.owner).await;
    let theirs = x.second("dp-theirs", &x.other).await;
    let me = x.me(&x.bot).await;
    let st = x.st();
    let root = x.post("dp-owner-token", None).await;
    let lease = x.lease(&x.a, &root).await;
    let call = |cause: Option<String>, to: Value, devices: Value| {
        let args = json!({ "channelId": x.ch, "threadRootId": root, "body": "do it", "to": to, "expect": "none", "devices": devices });
        let (st, me) = (&st, &me);
        async move {
            answer_call(st, me, &args, cause.as_deref(), None, cause.is_some(), true)
                .await
                .expect("answered")
        }
    };
    let cause = || Some(root.clone());
    // 시킨 사람을 모르거나, 부를 에이전트의 주인이 시킨 것이 아니면 거절한다 — 글도 서지 않는다.
    let before = x.count("select count(*)::text from message").await;
    assert_eq!(
        code(&call(None, json!([to]), json!([x.b])).await),
        "device_owner_only"
    );
    assert_eq!(
        code(&call(cause(), json!([theirs]), json!([x.b])).await),
        "device_owner_only"
    );
    assert_eq!(
        code(&call(cause(), json!([to]), json!([x.foreign])).await),
        "device_unavailable"
    );
    for (to, devices) in [
        (json!([to, theirs]), json!([x.b])),
        (json!([to]), json!([])),
        (json!([to]), json!("dp-b")),
    ] {
        assert_eq!(code(&call(cause(), to, devices).await), "bad_request");
    }
    // 나를 부르는 쪼개기에는 기기를 적지 않는다 — 옮기는 길은 `turn.wake` 다.
    let own = json!({ "channelId": x.ch, "threadRootId": root, "body": "do it", "to": [x.bot], "expect": "report", "devices": [x.b] });
    let out = answer_call(&st, &me, &own, Some(&root), None, true, true)
        .await
        .unwrap();
    assert_eq!(code(&out), "bad_request");
    assert!(out.contains("turn.wake"), "{out}");
    assert_eq!(x.count("select count(*)::text from message").await, before);
    assert_eq!(x.count(PICKS).await, "0");
    // 주인이 시킨 턴이면 글과 함께 적히고 감사에 남는다.
    let out = call(cause(), json!([to]), json!([x.b, x.a])).await;
    assert_eq!(code(&out), "", "{out}");
    let kept = one(&x.pool, "select (p.devices = array[$2, $3]::uuid[] and p.owner_id = $4::uuid and w.account_id = p.agent_id)::text from turn_device_pick p join wake w on w.message_id = p.message_id where p.agent_id = $1::uuid", &[&to, &x.b, &x.a, &x.owner]).await;
    assert_eq!(kept, "true");
    let audit = one(&x.pool, "select (actor_id = $1::uuid and detail->>'askedBy' = $2 and detail->>'tool' = 'agent.call')::text from audit_log where action = 'device.pick'", &[&x.bot, &x.owner]).await;
    assert_eq!(audit, "true");
    // 꺼져 있으면 모르는 칸처럼 버린다.
    x.switch("off").await;
    let out = call(cause(), json!([to]), json!([x.b])).await;
    assert_eq!(code(&out), "", "{out}");
    assert_eq!(
        (x.count(PICKS).await, x.count(AUDITS).await),
        ("1".into(), "1".into())
    );
    x.switch("on").await;
    x.end(&lease).await;
    // 다른 사람이 시킨 턴.
    let asked = x.post("dp-other-token", Some(&root)).await;
    x.lease(&x.a, &asked).await;
    assert_eq!(
        code(&call(Some(asked), json!([to]), json!([x.b])).await),
        "device_owner_only"
    );
}

#[tokio::test]
async fn a_moved_turn_keeps_its_work_and_who_asked() {
    let Some(x) = setup().await else { return };
    people(&x).await;
    // 예약으로 깬 턴의 임대에 시킨 사람을 잇는 스위치다 — 꺼져 있으면 옮긴 턴은 시킨 사람을 모르는 턴이 된다.
    run(&x.pool, "insert into switch_value (key, scope, value) values ('HARKROOM_PRINCIPAL_WAKE', 'all', 'on')", &[]).await;
    switches::reload(&x.pool).await.unwrap();
    let me = x.me(&x.bot).await;
    let st = x.st();
    let root = x.post("dp-owner-token", None).await;
    let wake = |cause: Option<String>, devices: Value| {
        let args = json!({ "channelId": x.ch, "threadRootId": root, "notBeforeSec": 60, "reason": "move", "devices": devices });
        let (st, me) = (&st, &me);
        async move {
            turn_wake::answer(st, me, &args, cause.as_deref(), None, cause.is_some())
                .await
                .expect("answered")
        }
    };
    let cause = || Some(root.clone());
    // 도는 턴이 없으면 기다릴 것이 없다.
    assert_eq!(code(&wake(None, json!([x.b])).await), "device_owner_only");
    assert_eq!(code(&wake(cause(), json!([x.b])).await), "no_running_turn");
    let lease = x.lease(&x.a, &root).await;
    x.live(&x.b, false).await;
    assert_eq!(code(&wake(cause(), json!([x.b])).await), "devices_off");
    x.live(&x.b, true).await;
    assert_eq!(x.count("select count(*)::text from agent_wake").await, "0");
    let out = wake(cause(), json!([x.b])).await;
    let v = said(&out);
    assert_eq!(v["move"]["devices"], json!([x.b]), "{out}");
    let line = v["message"]["id"].as_str().unwrap().to_owned();
    assert_eq!(
        v["message"]["body"], "move",
        "일을 이었으면 덧붙는 줄이 없다"
    );
    wake_loop::sweep(&x.pool).await.unwrap();
    assert_eq!(
        x.count("select count(*)::text from agent_wake where fired_at is null")
            .await,
        "1"
    );
    x.end(&lease).await;
    wake_loop::sweep(&x.pool).await.unwrap();
    // 울린 깨움은 앞 턴과 같은 일이고, 그 기기에만 임대가 나간다.
    let same = one(&x.pool, "select (n.auth_work_id is not null and n.auth_work_id = o.auth_work_id)::text from wake n, wake o where n.message_id = $1::uuid and o.message_id = $2::uuid and n.account_id = $3::uuid and o.account_id = $3::uuid", &[&line, &root, &x.bot]).await;
    assert_eq!(same, "true");
    assert!(matches!(
        issue(&x.pool, &x.bot, &x.a, &line, None).await.unwrap(),
        Issue::NoClaim { .. }
    ));
    let moved = x.lease(&x.b, &line).await;
    let asker = |id: String| {
        let pool = x.pool.clone();
        async move {
            one(&pool, "select coalesce(principal_account_id::text, '') from secret_turn_lease where id = $1::uuid", &[&id]).await
        }
    };
    assert_eq!(asker(moved.clone()).await, x.owner);
    assert_eq!(asker(lease).await, x.owner);
    assert_eq!(x.count(AUDITS).await, "1");
    // 옮긴 턴도 다시 옮길 수 있다 — 여전히 주인이 시킨 턴이다.
    assert_eq!(code(&wake(Some(line), json!([x.a])).await), "");
}

#[tokio::test]
async fn a_move_without_known_work_says_so() {
    let Some(x) = setup().await else { return };
    people(&x).await;
    // 일이 적히지 않은 부름.
    let root = x.call(None).await;
    x.lease(&x.a, &root).await;
    let args = json!({ "channelId": x.ch, "threadRootId": root, "notBeforeSec": 60, "reason": "move", "devices": [x.b] });
    let out = turn_wake::answer(&x.st(), &x.me(&x.bot).await, &args, Some(&root), None, true)
        .await
        .unwrap();
    let message = &said(&out)["message"];
    let line = "맡은 일을 다음 턴에 잇지 못했다 — 권한을 다시 물을 수 있다 · move";
    assert_eq!(message["body"], line, "{out}");
    assert_eq!(message["meta"]["wake"]["reason"], line, "{out}");
    let work = x
        .count("select count(auth_work_id)::text from agent_wake")
        .await;
    assert_eq!(work, "0", "짐작해서 채우지 않는다");
}

#[tokio::test]
async fn the_device_list_is_for_turns_of_the_owner() {
    let Some(x) = setup().await else { return };
    people(&x).await;
    let me = x.me(&x.bot).await;
    let root = x.post("dp-owner-token", None).await;
    let lease = x.lease(&x.a, &root).await;
    x.prefer(Some(&root), Some((&x.b, true))).await;
    x.live(&x.b, false).await;
    let args = json!({ "threadRootId": root });
    let list = |cause: Option<String>| {
        let (x, me, args) = (&x, &me, &args);
        async move {
            device_list::answer(&x.write, me, args, cause.as_deref())
                .await
                .unwrap()
        }
    };
    assert_eq!(
        said(&list(Some(root.clone())).await),
        json!({
            "devices": [
                { "id": x.a, "name": "dp-a", "live": true, "commandApproval": "모름" },
                { "id": x.b, "name": "dp-b", "live": false, "commandApproval": "모름" },
            ],
            "agentDevice": null,
            "threadDevice": { "deviceId": x.b, "only": true },
        })
    );
    assert_eq!(code(&list(None).await), "device_owner_only");
    x.end(&lease).await;
    x.prefer(Some(&root), None).await;
    let asked = x.post("dp-other-token", Some(&root)).await;
    x.lease(&x.a, &asked).await;
    assert_eq!(code(&list(Some(asked)).await), "device_owner_only");
    x.switch("off").await;
    assert_eq!(code(&list(Some(root.clone())).await), "device_pick_off");
}

#[tokio::test]
async fn a_thread_claim_follows_the_same_answer() {
    let Some(x) = setup().await else { return };
    let m = x.call(None).await;
    x.pick(&m, &[&x.b], None).await;
    for cause in [Some(m.as_str()), None] {
        assert_eq!(
            dp::claim_gate(&x.write, &x.bot, &m, cause, &x.a).await,
            Gate::NotHere
        );
        assert_eq!(
            dp::claim_gate(&x.write, &x.bot, &m, cause, &x.b).await,
            HERE
        );
    }
}

#[tokio::test]
async fn only_the_owner_sets_the_device() {
    use axum::http::Method;
    use harkroom_server::core::exec_combo_routes::ExecComboState;
    use harkroom_server::core::exec_credential_routes;
    use std::sync::Arc;
    let Some(x) = setup().await else { return };
    let admin = one(&x.pool, "insert into account(handle, display_name, kind, login_id, role, is_admin) values ('dp-admin', 'dp-admin', 'human', 'dp-admin', 'admin', true) returning id::text", &[]).await;
    for (who, t) in [
        (&x.owner, "dp-owner"),
        (&x.other, "dp-other"),
        (&admin, "dp-admin"),
        (&x.bot, "dp-bot"),
    ] {
        x.token(who, t).await;
    }
    run(
        &x.pool,
        "update channel set visibility = 'public' where id = $1::uuid",
        &[&x.ch],
    )
    .await;
    let root = x.call(None).await;
    let app = exec_credential_routes::routes(
        ExecComboState {
            write: x.write.clone(),
            trust: Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
        },
        AuthPools {
            read: x.pool.clone(),
            write: Some(x.pool.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        false,
        false,
        true,
    )
    .router;
    let base = format!("http://{}", common::serve(app).await);
    let path = format!("/exec/agents/{}/device", x.bot);
    let send = |who: &'static str, method: Method, query: String, body: String| {
        let (base, path) = (base.clone(), format!("{path}{query}"));
        async move {
            let bearer = format!("Bearer {who}");
            let headers = [
                ("authorization", bearer.as_str()),
                ("content-type", "application/json"),
            ];
            let (s, _, b) = common::send(&base, method, &path, &headers, &body).await;
            (s.as_u16(), b)
        }
    };
    let put = |who: &'static str, body: Value| {
        let r = send(who, Method::PUT, String::new(), body.to_string());
        async move { r.await.0 }
    };
    for who in ["dp-other", "dp-admin", "dp-bot"] {
        assert_eq!(put(who, json!({ "deviceId": x.a })).await, 403, "{who}");
        assert_eq!(
            send(who, Method::GET, String::new(), String::new()).await.0,
            403,
            "{who}"
        );
    }
    for bad in [
        json!({}),
        json!({ "deviceId": x.foreign }),
        json!({ "deviceId": [x.a, x.b] }),
        json!({ "deviceId": null, "only": true }),
        json!({ "deviceId": x.a, "threadRootId": x.ch }),
    ] {
        assert_eq!(put("dp-owner", bad.clone()).await, 400, "{bad}");
    }
    assert_eq!(put("dp-owner", json!({ "deviceId": x.a })).await, 204);
    let only = json!({ "deviceId": x.b, "only": true, "threadRootId": root });
    assert_eq!(put("dp-owner", only).await, 204);
    let q = format!("?threadRootId={root}");
    let (s, b) = send("dp-owner", Method::GET, q, String::new()).await;
    assert_eq!(s, 200, "{b}");
    let v: Value = serde_json::from_str(&b).unwrap();
    assert_eq!(v["agentDevice"], json!({ "deviceId": x.a, "only": false }));
    assert_eq!(v["threadDevice"], json!({ "deviceId": x.b, "only": true }));
    assert_eq!(v["devices"].as_array().unwrap().len(), 2);
    assert_eq!(put("dp-owner", json!({ "deviceId": null })).await, 204);
    let sets = "select count(*)::text from audit_log where action = 'device.preference_set'";
    assert_eq!(x.count(sets).await, "3");
    x.switch("off").await;
    assert_eq!(put("dp-owner", json!({ "deviceId": x.a })).await, 409);
}

// ── 이어지는 턴과 회차 ──

use harkroom_server::core::quota_wait::{Scheduled, Wait, schedule_line};

impl X {
    /// 사용 한도에 닿은 부름 `cause` 를 대기 줄로 잇는다.
    async fn limited(&self, root: &str, cause: Option<&str>) -> sqlx::Result<Scheduled> {
        schedule_line(&self.st(), &self.ch, root, &self.bot, Wait::Until(0), cause).await
    }

    /// 선 대기 줄의 글 id.
    async fn limited_line(&self, root: &str, cause: &str) -> String {
        match self.limited(root, Some(cause)).await.unwrap() {
            Scheduled::Posted(row) => serde_json::from_str::<Value>(&row).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned(),
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn a_limited_turn_goes_on_only_on_its_devices() {
    let Some(x) = setup().await else { return };
    let root = x.call(None).await;
    x.pick(&root, &[&x.b], None).await;
    let line = x.limited_line(&root, &root).await;
    assert_eq!(
        x.gate(&root, Call::Message(&line), &x.a).await,
        Gate::NotHere
    );
    assert_eq!(x.gate(&root, Call::Message(&line), &x.b).await, HERE);
    // 같은 부름이 또 닿으면 그 줄에 기댄다.
    let lean = |cause: String| {
        let (x, root) = (&x, &root);
        async move { x.limited(root, Some(&cause)).await.unwrap() }
    };
    assert_eq!(lean(root.clone()).await, Scheduled::AlreadyWaiting);
    // 목록이 없는 부름과 목록이 다른 부름은 그 줄을 나눠 쓰지 않는다.
    let free = x.call(Some(&root)).await;
    let free_line = x.limited_line(&root, &free).await;
    assert_eq!(x.gate(&root, Call::Message(&free_line), &x.a).await, FREE);
    let other = x.call(Some(&root)).await;
    x.pick(&other, &[&x.a], None).await;
    let other_line = x.limited_line(&root, &other).await;
    assert_eq!(x.gate(&root, Call::Message(&other_line), &x.a).await, HERE);
    assert_eq!(
        x.gate(&root, Call::Message(&other_line), &x.b).await,
        Gate::NotHere
    );
    // 줄이 여럿이어도 저마다 제 줄에 기댄다.
    for cause in [&root, &free, &other] {
        assert_eq!(lean(cause.clone()).await, Scheduled::AlreadyWaiting);
    }
    // 대기 줄로 이어진 턴이 또 닿아도 목록이 따라간다.
    run(
        &x.pool,
        "update agent_wake set fired_at = now() where message_id = $1::uuid",
        &[&line],
    )
    .await;
    let again = x.limited_line(&root, &line).await;
    assert_eq!(
        x.gate(&root, Call::Message(&again), &x.a).await,
        Gate::NotHere
    );
}

#[tokio::test]
async fn no_wait_line_when_its_devices_cannot_be_carried() {
    let Some(x) = setup().await else { return };
    let root = x.call(None).await;
    x.pick(&root, &[&x.b], None).await;
    let lines = || {
        x.count("select (select count(*) from agent_wake) || '/' || (select count(*) from message where meta ? 'wake')")
    };
    // 어느 부름인지 모르면 목록을 가릴 수 없다.
    assert!(x.limited(&root, None).await.is_err());
    run(&x.pool, "create function no_pick() returns trigger language plpgsql as $$ begin raise exception 'no'; end $$", &[]).await;
    run(&x.pool, "create trigger no_pick before insert on turn_device_pick for each row execute function no_pick()", &[]).await;
    assert!(x.limited(&root, Some(&root)).await.is_err());
    assert_eq!(lines().await, "0/0");
}

#[tokio::test]
async fn a_background_round_is_claimed_only_where_the_agent_runs() {
    use harkroom_server::core::mcp::bg_claim::claim;
    let Some(x) = setup().await else { return };
    run(&x.pool, "insert into bg_job (account_id, kind, day, input, not_before) values ($1::uuid, 'cleanup', current_date, '{}', now() - interval '1 minute')", &[&x.bot]).await;
    let take = |op: Option<String>| {
        let x = &x;
        async move {
            let out = claim(&x.pool, &x.pool, &x.bot, 0, true, op.as_deref())
                .await
                .unwrap();
            !said(&out)["job"].is_null()
        }
    };
    x.prefer(None, Some((&x.a, true))).await;
    // 정한 기기가 꺼져 있어도 다른 기기가 대신 집지 않는다.
    for live in [true, false] {
        x.live(&x.a, live).await;
        assert!(!take(Some(x.b.clone())).await);
        assert!(!take(None).await);
    }
    x.live(&x.a, true).await;
    assert!(take(Some(x.a.clone())).await);
    // 「여기서만」 이 아니면 꺼진 기기 대신 다른 기기가 집는다.
    run(
        &x.pool,
        "update bg_job set status = 'queued', claimed_at = null",
        &[],
    )
    .await;
    x.prefer(None, Some((&x.a, false))).await;
    assert!(!take(Some(x.b.clone())).await);
    x.live(&x.a, false).await;
    assert!(take(Some(x.b.clone())).await);
}

#[tokio::test]
async fn moves_stop_at_the_limit_until_the_owner_writes() {
    let Some(x) = setup().await else { return };
    people(&x).await;
    let me = x.me(&x.bot).await;
    let st = x.st();
    let root = x.post("dp-owner-token", None).await;
    x.lease(&x.a, &root).await;
    let go = || {
        let args = json!({ "channelId": x.ch, "threadRootId": root, "notBeforeSec": 60, "reason": "move", "devices": [x.b] });
        let (st, me, root) = (&st, &me, &root);
        async move {
            code(
                &turn_wake::answer(st, me, &args, Some(root), None, true)
                    .await
                    .expect("answered"),
            )
        }
    };
    // 나란히 걸어도 상한을 넘지 않는다.
    let (a, b, c, d, e, f, g) = tokio::join!(go(), go(), go(), go(), go(), go(), go());
    let all = [a, b, c, d, e, f, g];
    let ok = all.iter().filter(|c| c.is_empty()).count() as i64;
    assert_eq!(ok, dp::MOVES_PER_THREAD, "{all:?}");
    assert!(
        all.iter().all(|c| c.is_empty() || c == dp::MOVE_LIMIT_CODE),
        "{all:?}"
    );
    let lines = "select count(*)::text from message where meta ? 'wake'";
    assert_eq!(
        x.count(lines).await,
        ok.to_string(),
        "거절은 줄을 남기지 않는다"
    );
    assert_eq!(x.count(AUDITS).await, ok.to_string());
    // 다른 사람의 글로는 풀리지 않고, 주인이 쓰면 다시 옮길 수 있다.
    x.post("dp-other-token", Some(&root)).await;
    assert_eq!(go().await, dp::MOVE_LIMIT_CODE);
    x.post("dp-owner-token", Some(&root)).await;
    assert_eq!(go().await, "");
    // 에이전트의 시간당 상한은 스레드를 가리지 않는다.
    run(
        &x.pool,
        "with m as (insert into message(channel_id, author_id, body, kind, meta) \
           select $1::uuid, $2::uuid, 'm', 'user', '{\"kind\":\"wake\",\"wake\":{}}' from generate_series(1, 20) returning id) \
         insert into turn_device_pick (agent_id, message_id, devices, owner_id, picked_by) \
           select $2::uuid, m.id, array[$3]::uuid[], $4::uuid, $2::uuid from m",
        &[&x.ch, &x.bot, &x.b, &x.owner],
    )
    .await;
    assert_eq!(go().await, dp::MOVE_LIMIT_CODE);
}

// ── 깨움 보내기 ──

use harkroom_server::core::operator_hub::{OpOut, OperatorHub};
use harkroom_server::core::wake_deliver::{self, Sent, Sweep, deliver};
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;

impl X {
    fn attach(&self, hub: &OperatorHub, op: &str) -> UnboundedReceiver<OpOut> {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let reg = hub.add_operator(op, tx);
        hub.on_operator_message(
            &reg,
            &json!({ "type": "hello", "protocol": 1, "capabilities": {}, "runners": [], "sessions": [],
                "wakeFrames": true, "poolAgents": [self.bot] })
            .to_string(),
        );
        rx
    }

    /// 기기 목록을 적은 부름과 그 깨움 — 제품처럼 `inbox.updated` 까지 한 tx 다.
    async fn called(&self, devices: &[&str]) -> String {
        let list: Vec<String> = devices.iter().map(|s| s.to_string()).collect();
        let mut tx = self.pool.begin().await.unwrap();
        let m: String = sqlx::query_scalar("insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text")
            .bind(&self.ch).bind(&self.owner).fetch_one(&mut *tx).await.unwrap();
        sqlx::query("insert into wake(origin, account_id, message_id, channel_id, thread_root_id, reason) values ('human_post', $1::uuid, $2::uuid, $3::uuid, $2::uuid, 'mention')")
            .bind(&self.bot).bind(&m).bind(&self.ch).execute(&mut *tx).await.unwrap();
        if !list.is_empty() {
            dp::write(&mut tx, &self.bot, &m, &list, &self.owner, &self.bot, None)
                .await
                .unwrap();
        }
        let e = json!({ "type": "inbox.updated", "accountId": self.bot });
        harkroom_server::write::emit_event(&mut tx, &e)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        m
    }
}

/// `within` 안에 온 `wake` 프레임들의 글 id.
async fn woken(rx: &mut UnboundedReceiver<OpOut>, want: usize, within: Duration) -> Vec<String> {
    let mut got = vec![];
    let _ = tokio::time::timeout(within, async {
        while got.len() < want {
            let Some(OpOut::Text(t)) = rx.recv().await else {
                continue;
            };
            let f: Value = serde_json::from_str(&t).unwrap();
            if f["type"] == "wake" {
                got.push(f["messageId"].as_str().unwrap().to_owned());
            }
        }
    })
    .await;
    got
}

#[tokio::test]
async fn hinted_sweeps_reuse_the_answer_for_unsent_wakes() {
    let Some(x) = setup().await else { return };
    let hub = OperatorHub::new();
    let (_a, _b) = (x.attach(&hub, &x.a), x.attach(&hub, &x.b));
    let mut sent = Sent::default();
    let mut sweep = async |how| {
        deliver(&x.pool, &hub, &mut sent, Instant::now(), how)
            .await
            .unwrap()
    };
    x.prefer(None, Some((&x.a, true))).await;
    x.called(&[]).await;
    assert_eq!(sweep(Sweep::Hinted).await, 1);
    // 정한 기기를 거둬도 이벤트 훑기는 다시 읽지 않는다 — 새 깨움만 읽어 두 기기에 보낸다.
    x.prefer(None, None).await;
    assert_eq!(sweep(Sweep::Hinted).await, 0);
    x.called(&[]).await;
    assert_eq!(sweep(Sweep::Hinted).await, 2);
    // 주기 훑기가 새로 읽어 남은 쌍을 보낸다.
    assert_eq!(sweep(Sweep::Full).await, 1);
    assert_eq!(sweep(Sweep::Full).await, 0);
}

/// 바로 보내기와 기기 고르기를 함께 켠다 — 주기를 기다리지 않고, 고른 기기에만 간다.
#[tokio::test]
async fn a_picked_call_goes_out_at_once_and_only_to_its_device() {
    use harkroom_server::core::events::{Hub, spawn_outbox_listener};
    let Some(x) = setup().await else { return };
    let (events, hub) = (Hub::new(), OperatorHub::new());
    let (mut a, mut b) = (x.attach(&hub, &x.a), x.attach(&hub, &x.b));
    let url = std::env::var("HARKROOM_TEST_DATABASE_URL").unwrap();
    spawn_outbox_listener(x.pool.clone(), url, events.clone());
    // 첫 훑기 뒤로는 이벤트만 보낸다.
    wake_deliver::spawn(
        x.pool.clone(),
        hub.clone(),
        events,
        Duration::from_secs(3_600),
    );
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    let soon = Duration::from_secs(3);
    let listed = x.called(&[&x.b, &x.a]).await;
    assert_eq!(woken(&mut b, 1, soon).await, [listed]);
    x.prefer(None, Some((&x.a, true))).await;
    let only = x.called(&[]).await;
    assert_eq!(woken(&mut a, 1, soon).await, std::slice::from_ref(&only));
    // 다른 기기에는 아무것도 가지 않았다.
    let quiet = Duration::from_millis(1_500);
    let (to_a, to_b) = tokio::join!(woken(&mut a, 1, quiet), woken(&mut b, 1, quiet));
    assert!(to_a.is_empty() && to_b.is_empty(), "{to_a:?} {to_b:?}");
}
