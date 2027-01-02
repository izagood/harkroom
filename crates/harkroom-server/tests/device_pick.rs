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
    // 앱이 제 언어로 그릴 표지다. 기기는 싣지 않는다 — 채널의 모두가 보는 글이다.
    assert_eq!(message["meta"]["wake"]["deviceMove"], json!({}), "{out}");
    assert_eq!(
        message["meta"]["wake"]["notLinked"],
        json!({ "reason": "move" })
    );
    assert!(!message.to_string().contains(&x.b), "{message}");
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

use harkroom_server::core::card_ui::{ORIGIN_SERVER_CHOICE, project_card_ui};
use harkroom_server::core::device_wait::{self, Answered, decide};
use harkroom_server::core::{delegation_recall, msg_edit, requester_wakes};

/// 봇은 기기 b 에서만 돌고 b 는 꺼져 있다.
async fn waiting() -> Option<X> {
    let x = setup().await?;
    people(&x).await;
    let missing = harkroom_server::write::missing_in(&x.pool, device_wait::PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    device_wait::enable();
    run(&x.pool, "insert into switch_value (key, scope, value) values ('HARKROOM_PRINCIPAL_WAKE', 'all', 'on')", &[]).await;
    switches::reload(&x.pool).await.unwrap();
    x.prefer(None, Some((&x.b, true))).await;
    x.live(&x.b, false).await;
    Some(x)
}

impl X {
    async fn sweep(&self) {
        wake_loop::sweep(&self.pool).await.unwrap();
    }

    /// 카드에 실제 길로 답하거나(`ask-answer`) 닫는다(`ask-close`) — 상태 코드.
    async fn http(&self, token: &str, card: &str, way: &str, body: Value) -> u16 {
        let r = harkroom_server::core::ask::routes(
            harkroom_server::core::ask::AskState {
                read: self.pool.clone(),
                write: self.pool.clone(),
                deny: None,
                approve: None,
                owner_notice: None,
            },
            AuthPools {
                read: self.pool.clone(),
                write: Some(self.pool.clone()),
            },
            std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        let base = format!("http://{}", common::serve(r.router).await);
        let bearer = format!("Bearer {token}");
        let (s, _, _) = common::send(
            &base,
            axum::http::Method::POST,
            &format!("/channels/{}/messages/{card}/{way}", self.ch),
            &[
                ("authorization", bearer.as_str()),
                ("content-type", "application/json"),
            ],
            &body.to_string(),
        )
        .await;
        s.as_u16()
    }

    /// 부름을 남긴 채 글자만 고친다.
    async fn edit(&self, token: &str, message: &str) {
        let r = msg_edit::routes(
            msg_edit::EditState {
                read: self.pool.clone(),
                write: self.pool.clone(),
            },
            AuthPools {
                read: self.pool.clone(),
                write: Some(self.pool.clone()),
            },
            std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        let base = format!("http://{}", common::serve(r.router).await);
        let bearer = format!("Bearer {token}");
        let (s, _, b) = common::send(
            &base,
            axum::http::Method::PATCH,
            &format!("/channels/{}/messages/{message}", self.ch),
            &[
                ("authorization", bearer.as_str()),
                ("content-type", "application/json"),
            ],
            &json!({ "body": "@dp-bot go, please" }).to_string(),
        )
        .await;
        assert_eq!(s.as_u16(), 200, "{b:?}");
    }

    /// 부른 글 `call` 의 기다림 — `open`, `fired`, 아니면 끝난 까닭.
    async fn wait_of(&self, call: &str) -> String {
        one(&self.pool, "select coalesce((select coalesce(ended_how, case when fired_at is null then 'open' else 'fired' end) from device_wait where call_id = $1::uuid), 'none')", &[call]).await
    }

    async fn line_of(&self, call: &str) -> String {
        one(
            &self.pool,
            "select line_id::text from device_wait where call_id = $1::uuid",
            &[call],
        )
        .await
    }

    async fn wakes(&self, message: &str) -> String {
        one(&self.pool, "select coalesce(string_agg(origin || ':' || state, ',' order by created_at), '') from wake where message_id = $1::uuid", &[message]).await
    }
}

#[tokio::test]
async fn a_call_waits_for_its_device_and_starts_once() {
    let Some(x) = waiting().await else { return };
    let first = x.post("dp-owner-token", None).await;
    x.sweep().await;
    assert_eq!(x.wait_of(&first).await, "open");
    assert_eq!(x.wakes(&first).await, "human_post:canceled");
    // 같은 스레드의 다음 부름은 제 줄로 기다린다. 사람의 답글은 앞 줄을 울리지 않는다.
    let second = x.post("dp-owner-token", Some(&first)).await;
    x.sweep().await;
    x.sweep().await;
    assert_eq!(
        x.count(
            "select count(*)::text from device_wait where fired_at is null and ended_at is null"
        )
        .await,
        "2"
    );
    let line = x.line_of(&first).await;
    assert_ne!(line, x.line_of(&second).await);
    assert_eq!(x.wakes(&line).await, "");
    assert_eq!(x.count("select count(*)::text from agent_wake").await, "0");
    // 다른 기기가 켜져 있어도 시작하지 않는다. 고른 기기가 켜지면 한 번 시작한다.
    x.live(&x.b, true).await;
    x.sweep().await;
    x.sweep().await;
    assert_eq!(x.wakes(&line).await, "device_wait:pending");
    let same = one(&x.pool, "select (n.auth_work_id is not null and n.auth_work_id = o.auth_work_id and k.assignee_account_id = n.account_id and d.root_work_id = k.root_id)::text from wake n, wake o, auth_work k, device_wait d where n.message_id = $1::uuid and o.message_id = $2::uuid and k.id = n.auth_work_id and d.line_id = n.message_id", &[&line, &first]).await;
    assert_eq!(same, "true");
    assert!(matches!(
        issue(&x.pool, &x.bot, &x.a, &line, None).await.unwrap(),
        Issue::NoClaim { .. }
    ));
    let lease = x.lease(&x.b, &line).await;
    let asker = one(&x.pool, "select coalesce(principal_account_id::text, '') from secret_turn_lease where id = $1::uuid", &[&lease]).await;
    assert_eq!(asker, x.owner);
}

#[tokio::test]
async fn a_call_to_an_off_device_is_posted_and_carries_its_list() {
    let Some(x) = waiting().await else { return };
    x.prefer(None, None).await;
    let to = x.second("dp-two", &x.owner).await;
    // 접속도 끊긴 상대다.
    run(
        &x.pool,
        "delete from agent_presence where account_id = $1::uuid",
        &[&to],
    )
    .await;
    let (me, st) = (x.me(&x.bot).await, x.st());
    let root = x.post("dp-owner-token", None).await;
    let lease = x.lease(&x.a, &root).await;
    let args = json!({ "channelId": x.ch, "threadRootId": root, "body": "do it", "to": [to], "expect": "report", "devices": [x.b] });
    let out = answer_call(&st, &me, &args, Some(&root), None, true, true)
        .await
        .unwrap();
    assert_eq!(code(&out), "", "{out}");
    let call = one(
        &x.pool,
        "select message_id::text from turn_device_pick where agent_id = $1::uuid",
        &[&to],
    )
    .await;
    x.sweep().await;
    assert_eq!(x.wait_of(&call).await, "open", "{}", x.wakes(&call).await);
    let kept = one(&x.pool, "select (k.assignee_account_id = $1::uuid and k.parent_id is not null and d.requester_id = $2::uuid and d.delegation_id is not null and p.devices = array[$3]::uuid[])::text from device_wait d join auth_work k on k.id = d.auth_work_id join turn_device_pick p on p.message_id = d.line_id and p.agent_id = d.agent_id where d.call_id = $4::uuid", &[&to, &x.owner, &x.b, &call]).await;
    assert_eq!(kept, "true");
    // 기다리는 동안과 막 시작했을 때는 「턴이 안 섬」 이 아니다.
    run(
        &x.pool,
        "update team_delegation set created_at = now() - interval '1 hour'",
        &[],
    )
    .await;
    for (fired, seen) in [
        ("null", 0),
        ("now() - interval '1 minute'", 0),
        ("now() - interval '30 minutes'", 1),
        ("null", 0),
    ] {
        run(
            &x.pool,
            &format!("update device_wait set fired_at = {fired}"),
            &[],
        )
        .await;
        let found = delegation_recall::unjudged(&x.pool, 600, 60).await.unwrap();
        assert_eq!(found.len(), seen, "{fired}: {found:?}");
    }
    // 맡긴 일이 닫히면 기기가 켜져도 시작하지 않고 알린다.
    run(
        &x.pool,
        "update team_delegation_item set outcome = 'canceled', closed_at = now()",
        &[],
    )
    .await;
    run(
        &x.pool,
        "update team_delegation set notified_at = now()",
        &[],
    )
    .await;
    x.live(&x.b, true).await;
    x.sweep().await;
    assert_eq!(x.wait_of(&call).await, "closed");
    assert_eq!(
        x.count("select count(*)::text from message where meta ? 'deviceWaitEnded' and kind = 'system' and lane = 'human'")
            .await,
        "1"
    );
    assert_eq!(
        x.count(
            "select meta->'deviceWaitEnded'->>'callId' from message where meta ? 'deviceWaitEnded'"
        )
        .await,
        call
    );
    // 그 밖의 까닭으로 시작하지 못하면 맡긴 쪽에 돌려준다.
    x.live(&x.b, false).await;
    let out = answer_call(&st, &me, &args, Some(&root), None, true, true)
        .await
        .unwrap();
    assert_eq!(code(&out), "", "{out}");
    x.sweep().await;
    let call = x
        .count("select call_id::text from device_wait where ended_at is null")
        .await;
    run(
        &x.pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[&to],
    )
    .await;
    x.sweep().await;
    assert_eq!(x.wait_of(&call).await, "agent_off");
    assert_eq!(
        x.wakes(&call).await,
        "delegation:canceled,delegation_done:pending"
    );
    x.end(&lease).await;
}

#[tokio::test]
async fn nothing_starts_when_a_check_fails() {
    let Some(x) = waiting().await else { return };
    let cases: &[(&str, &str, &str)] = &[
        (
            "gone",
            "update message set deleted_at = now() where id = $1::uuid",
            "select $1::uuid",
        ),
        (
            "gone",
            "update channel set archived_at = now() where id = (select channel_id from message where id = $1::uuid)",
            "update channel set archived_at = null where $1 <> ''",
        ),
        (
            "agent_off",
            "update account set disabled_at = now() where handle = 'dp-bot' and $1 <> ''",
            "update account set disabled_at = null where $1 <> ''",
        ),
        (
            "requester",
            "update account set disabled_at = now() where handle = 'dp-other' and $1 <> ''",
            "update account set disabled_at = null where $1 <> ''",
        ),
        (
            "requester",
            "update agent_config set invoke_scope = 'owner' where $1 <> ''",
            "update agent_config set invoke_scope = 'community' where $1 <> ''",
        ),
        (
            "requester",
            "update channel set visibility = 'private' where $1 <> ''",
            "update channel set visibility = 'public' where $1 <> ''",
        ),
        (
            "unknown",
            "update device_wait set auth_work_id = gen_random_uuid() where call_id = $1::uuid",
            "select $1::uuid",
        ),
        (
            "unknown",
            "update device_wait set auth_work_id = null where call_id = $1::uuid",
            "select $1::uuid",
        ),
        (
            "devices",
            "insert into agent_device_pref (agent_id, thread_root_id, device_id, only_here, set_by) select g.account_id, $1::uuid, o.id, true, g.owner_account_id from agent_config g, operator o where o.name = 'dp-a'",
            "delete from agent_device_pref where thread_root_id = $1::uuid",
        ),
    ];
    for (want, break_it, mend) in cases {
        x.live(&x.b, false).await;
        let call = x.post("dp-other-token", None).await;
        x.sweep().await;
        assert_eq!(x.wait_of(&call).await, "open", "{break_it}");
        let line = x.line_of(&call).await;
        run(&x.pool, break_it, &[&call]).await;
        x.live(&x.b, true).await;
        x.sweep().await;
        assert_eq!(x.wait_of(&call).await, *want, "{break_it}");
        assert_eq!(x.wakes(&line).await, "", "{break_it}");
        run(&x.pool, mend, &[&call]).await;
    }
}

#[tokio::test]
async fn stopping_closes_the_waits_of_that_person_only() {
    let Some(x) = waiting().await else { return };
    let root = x.post("dp-owner-token", None).await;
    let theirs = x.post("dp-other-token", Some(&root)).await;
    x.sweep().await;
    let scope = requester_wakes::Scope {
        agent: &x.bot,
        thread: &root,
        who: &x.owner,
        delegation: None,
    };
    requester_wakes::close(&x.pool, scope).await;
    assert_eq!(x.wait_of(&root).await, "stopped");
    assert_eq!(x.wait_of(&theirs).await, "open");
    // 이미 깨웠지만 아직 안 뜬 것도 닫는다.
    x.live(&x.b, true).await;
    x.sweep().await;
    let line = x.line_of(&theirs).await;
    assert_eq!(x.wakes(&line).await, "device_wait:pending");
    let scope = requester_wakes::Scope {
        who: &x.other,
        ..scope
    };
    requester_wakes::close(&x.pool, scope).await;
    assert_eq!(x.wakes(&line).await, "device_wait:canceled");
}

#[tokio::test]
async fn an_edited_call_still_starts_from_its_line_only() {
    let Some(x) = waiting().await else { return };
    for case in ["start", "stop", "revoke"] {
        x.live(&x.b, false).await;
        let call = x.post("dp-other-token", None).await;
        x.sweep().await;
        assert_eq!(x.wait_of(&call).await, "open", "{case}");
        let line = x.line_of(&call).await;
        x.edit("dp-other-token", &call).await;
        match case {
            "stop" => {
                let scope = requester_wakes::Scope {
                    agent: &x.bot,
                    thread: &call,
                    who: &x.other,
                    delegation: None,
                };
                requester_wakes::close(&x.pool, scope).await;
            }
            "revoke" => {
                run(
                    &x.pool,
                    "update agent_config set invoke_scope = 'owner'",
                    &[],
                )
                .await
            }
            _ => {}
        }
        x.live(&x.b, true).await;
        x.sweep().await;
        // 시작했거나 끝난 뒤에 고쳐도 같다.
        x.edit("dp-other-token", &call).await;
        x.sweep().await;
        let (wait, wakes) = match case {
            "stop" => ("stopped", ""),
            "revoke" => ("requester", ""),
            _ => ("fired", "device_wait:pending"),
        };
        assert_eq!(x.wait_of(&call).await, wait, "{case}");
        assert_eq!(x.wakes(&line).await, wakes, "{case}");
        assert_eq!(x.wakes(&call).await, "human_post:canceled", "{case}");
        assert!(
            matches!(
                issue(&x.pool, &x.bot, &x.b, &call, None).await.unwrap(),
                Issue::NotInvoked
            ),
            "{case}"
        );
        if case == "start" {
            let lease = x.lease(&x.b, &line).await;
            x.end(&lease).await;
        }
    }
}

#[tokio::test]
async fn after_seven_days_only_the_owner_decides() {
    let Some(x) = waiting().await else { return };
    let overdue = "update device_wait set ask_at = now(), created_at = now() - interval '7 days' where call_id = $1::uuid";
    let card = |call: String| {
        let pool = x.pool.clone();
        async move {
            one(&pool, "select coalesce((select card_id::text from device_wait where call_id = $1::uuid), '')", &[&call]).await
        }
    };
    let call = x.post("dp-other-token", None).await;
    x.sweep().await;
    run(&x.pool, overdue, &[&call]).await;
    x.sweep().await;
    x.sweep().await;
    let asked = card(call.clone()).await;
    assert_ne!(asked, "");
    assert_eq!(
        x.count("select count(*)::text from message where meta ? 'deviceWaitCard'")
            .await,
        "1"
    );
    // 「여기서만」 이라 풀 수 없다 — 선택지가 없다.
    let options = one(&x.pool, "select string_agg(o->>'id', ',') from message m, jsonb_array_elements(m.meta->'ask'->'options') o where m.id = $1::uuid", &[&asked]).await;
    assert_eq!(options, "keep,stop");
    // 답하기 전에는 기기가 켜져도 시작하지 않는다.
    x.live(&x.b, true).await;
    x.sweep().await;
    assert_eq!(x.wait_of(&call).await, "open");
    for (token, way, body) in [
        (
            "dp-other-token",
            "ask-answer",
            json!({ "optionId": "keep" }),
        ),
        ("dp-owner-token", "ask-answer", json!({ "text": "go" })),
        ("dp-owner-token", "ask-close", json!({})),
        ("dp-owner-token", "ask-close", json!({ "reason": "held" })),
    ] {
        let got = x.http(token, &asked, way, body.clone()).await;
        assert!((400..500).contains(&got), "{token} {way} {body}: {got}");
    }
    for (who, session) in [(&x.other, true), (&x.owner, false)] {
        assert_eq!(
            decide(&x.pool, who, session, &asked, "keep").await.unwrap(),
            Answered::Forbidden
        );
    }
    let press = |card: String, option: &'static str| {
        let (pool, owner) = (x.pool.clone(), x.owner.clone());
        async move { decide(&pool, &owner, true, &card, option).await.unwrap() }
    };
    assert_eq!(press(asked.clone(), "release").await, Answered::Over);
    // 화면은 입력 칸을 그리지 않는다.
    let fields = one(
        &x.pool,
        "select meta::text from message where id = $1::uuid",
        &[&asked],
    )
    .await;
    let tree = project_card_ui(
        &serde_json::from_str(&fields).unwrap(),
        Some(ORIGIN_SERVER_CHOICE),
    )
    .unwrap()
    .to_string();
    assert!(!tree.contains("TextField"), "{tree}");
    assert_eq!(press(asked.clone(), "keep").await, Answered::Done);
    assert_eq!(press(asked, "keep").await, Answered::NotMine);
    // 대기 줄의 날짜도 다시 물을 날로 바뀐다.
    let moved = "select (d.ask_at > now() + $2::interval and date_trunc('milliseconds', d.ask_at) = (l.meta->'wake'->>'wakeAt')::timestamptz)::text from device_wait d join message l on l.id = d.line_id where d.call_id = $1::uuid";
    assert_eq!(one(&x.pool, moved, &[&call, "6 days"]).await, "true");
    x.sweep().await;
    assert_eq!(x.wait_of(&call).await, "fired");

    // 답 없이 지워진 카드는 하루 뒤에 다시 묻는다.
    x.live(&x.b, false).await;
    let call = x.post("dp-other-token", None).await;
    x.sweep().await;
    run(&x.pool, overdue, &[&call]).await;
    x.sweep().await;
    let gone = card(call.clone()).await;
    run(
        &x.pool,
        "update message set deleted_at = now() where id = $1::uuid",
        &[&gone],
    )
    .await;
    x.sweep().await;
    assert_eq!(card(call.clone()).await, "");
    assert_eq!(one(&x.pool, moved, &[&call, "23 hours"]).await, "true");

    // 부름에 적은 기기는 풀 수 있다 — 근거는 처음 시킨 사람의 일 그대로다.
    x.live(&x.b, false).await;
    x.prefer(None, None).await;
    let call = x.post("dp-other-token", None).await;
    x.pick(&call, &[&x.b], None).await;
    x.sweep().await;
    run(&x.pool, overdue, &[&call]).await;
    x.sweep().await;
    assert_eq!(
        press(card(call.clone()).await, "release").await,
        Answered::Done
    );
    x.sweep().await;
    assert_eq!(x.wait_of(&call).await, "fired");
    let line = x.line_of(&call).await;
    let lease = x.lease(&x.a, &line).await;
    let basis = one(&x.pool, "select (k.requester_account_id = $2::uuid and l.principal_account_id = $2::uuid)::text from secret_turn_lease l join auth_work k on k.id = l.auth_work_id where l.id = $1::uuid", &[&lease, &x.other]).await;
    assert_eq!(basis, "true");

    // 그만두면 시작하지 않고 알린다.
    let call = x.post("dp-other-token", None).await;
    x.pick(&call, &[&x.b], None).await;
    x.sweep().await;
    run(&x.pool, overdue, &[&call]).await;
    x.sweep().await;
    let asked = card(call.clone()).await;
    let got = x
        .http(
            "dp-owner-token",
            &asked,
            "ask-answer",
            json!({ "optionId": "stop" }),
        )
        .await;
    assert_eq!(got, 200);
    x.live(&x.b, true).await;
    x.sweep().await;
    assert_eq!(x.wait_of(&call).await, "stopped");
}

#[tokio::test]
async fn a_start_that_never_left_goes_back_to_waiting() {
    let Some(x) = waiting().await else { return };
    let call = x.post("dp-owner-token", None).await;
    x.sweep().await;
    x.live(&x.b, true).await;
    x.sweep().await;
    assert_eq!(x.wait_of(&call).await, "fired");
    x.live(&x.b, false).await;
    run(
        &x.pool,
        "update device_wait set fired_at = now() - interval '5 minutes' where call_id = $1::uuid",
        &[&call],
    )
    .await;
    x.sweep().await;
    assert_eq!(x.wait_of(&call).await, "open");
    let line = x.line_of(&call).await;
    assert_eq!(x.wakes(&line).await, "device_wait:canceled");
    x.live(&x.b, true).await;
    x.sweep().await;
    assert_eq!(
        x.wakes(&line).await,
        "device_wait:canceled,device_wait:pending"
    );
    // 스위치를 내리면 기다리기만 한다.
    x.live(&x.b, false).await;
    let call = x.post("dp-owner-token", None).await;
    x.sweep().await;
    x.switch("off").await;
    x.live(&x.b, true).await;
    x.sweep().await;
    assert_eq!(x.wait_of(&call).await, "open");
}

// ── 화면이 부르는 길 ──

impl X {
    /// 대기 줄의 길을 실제로 부른다 — (상태, 오류 코드 또는 본문).
    async fn on_line(&self, token: &str, line: &str, way: &str, body: Value) -> (u16, Value) {
        use harkroom_server::core::exec_combo_routes::ExecComboState;
        let app = harkroom_server::core::exec_credential_routes::routes(
            ExecComboState {
                write: self.pool.clone(),
                trust: std::sync::Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
            },
            AuthPools {
                read: self.pool.clone(),
                write: Some(self.pool.clone()),
            },
            std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
            false,
            false,
            true,
        )
        .router;
        let base = format!("http://{}", common::serve(app).await);
        let bearer = format!("Bearer {token}");
        let (method, path) = match way {
            "" => (axum::http::Method::GET, format!("/device-lines/{line}")),
            w => (
                axum::http::Method::POST,
                format!("/device-lines/{line}/{w}"),
            ),
        };
        let (s, _, b) = common::send(
            &base,
            method,
            &path,
            &[
                ("authorization", bearer.as_str()),
                ("content-type", "application/json"),
            ],
            &body.to_string(),
        )
        .await;
        let v: Value = serde_json::from_str(&b).unwrap_or(Value::Null);
        let code = v["error"]["code"].clone();
        (s.as_u16(), if code.is_null() { v } else { code })
    }

    async fn start(&self, token: &str, line: &str, device: &str) -> (u16, Value) {
        self.on_line(token, line, "start", json!({ "deviceId": device }))
            .await
    }

    /// `device` 를 적은 부름을 기다리게 둔다 — (부른 글, 대기 줄).
    async fn parked(&self, device: &str) -> (String, String) {
        let call = self.post("dp-other-token", None).await;
        self.pick(&call, &[device], None).await;
        self.sweep().await;
        assert_eq!(self.wait_of(&call).await, "open");
        let line = self.line_of(&call).await;
        (call, line)
    }

    async fn wake_meta(&self, line: &str) -> Value {
        let t = one(
            &self.pool,
            "select (meta->'wake')::text from message where id = $1::uuid",
            &[line],
        )
        .await;
        serde_json::from_str(&t).unwrap()
    }
}

const OWNER: &str = "dp-owner-token";
const OTHER: &str = "dp-other-token";

#[tokio::test]
async fn the_owner_starts_a_waiting_call_on_another_device() {
    let Some(x) = waiting().await else { return };
    x.prefer(None, None).await;
    let (call, line) = x.parked(&x.b).await;
    // 이름은 주인만 읽는다. 쓸 연결이 없는 기기도 까닭과 함께 보인다.
    let spare = one(&x.pool, "insert into operator(owner_account_id, name, token_hash, last_seen_at) values ($1::uuid, 'dp-spare', 'dp-spare', now()) returning id::text", &[&x.owner]).await;
    let (s, v) = x.on_line(OWNER, &line, "", Value::Null).await;
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        (&v["kind"], &v["state"], &v["canMove"]),
        (&json!("wait"), &json!("waiting"), &json!(true))
    );
    let of = |id: &str| {
        v["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["id"] == id)
            .cloned()
            .unwrap()
    };
    assert_eq!(
        (&of(&x.b)["picked"], &of(&x.b)["live"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(of(&x.a)["usable"], true);
    assert_eq!(of(&spare)["why"], "no_connection");
    for way in ["", "start", "stop"] {
        let body = json!({ "deviceId": x.a });
        assert_eq!(x.on_line(OTHER, &line, way, body).await.0, 403, "{way}");
    }
    let shown = one(
        &x.pool,
        "select body || meta::text from message where id = $1::uuid",
        &[&line],
    )
    .await;
    assert!(!shown.contains("dp-b") && !shown.contains(&x.b), "{shown}");
    // 못 옮기면 고른 기기도 그대로다.
    for (device, want) in [(&x.foreign, 400), (&spare, 400), (&x.b, 409)] {
        assert_eq!(x.start(OWNER, &line, device).await.0, want);
    }
    let picked = "select devices::text from turn_device_pick where message_id = $1::uuid";
    assert_eq!(one(&x.pool, picked, &[&line]).await, format!("{{{}}}", x.b));
    // 나란히 눌러도 한 번 시작한다.
    let (p, q) = tokio::join!(x.start(OWNER, &line, &x.a), x.start(OWNER, &line, &x.a));
    let mut got = [p.0, q.0];
    got.sort();
    assert_eq!(got, [204, 409]);
    assert_eq!(x.start(OWNER, &line, &x.a).await.1, "already_started");
    assert_eq!(
        x.on_line(OWNER, &line, "stop", json!({})).await.1,
        "already_started"
    );
    assert_eq!(x.wait_of(&call).await, "fired");
    assert_eq!(x.wakes(&line).await, "device_wait:pending");
    assert_eq!(x.wake_meta(&line).await["deviceWait"]["moved"], true);
    // 근거는 처음 시킨 사람의 일이고, 누른 주인의 것이 되지 않는다. 설정도 그대로다.
    let lease = x.lease(&x.a, &line).await;
    let basis = one(&x.pool, "select (k.requester_account_id = $2::uuid and l.principal_account_id = $2::uuid)::text from secret_turn_lease l join auth_work k on k.id = l.auth_work_id where l.id = $1::uuid", &[&lease, &x.other]).await;
    assert_eq!(basis, "true");
    assert_eq!(
        x.count("select count(*)::text from agent_device_pref")
            .await,
        "0"
    );
}

#[tokio::test]
async fn a_fixed_wait_cannot_move_but_can_stop() {
    let Some(x) = waiting().await else { return };
    let call = x.post(OTHER, None).await;
    x.sweep().await;
    let line = x.line_of(&call).await;
    let (_, v) = x.on_line(OWNER, &line, "", Value::Null).await;
    assert_eq!(v["canMove"], false, "{v}");
    assert_eq!(
        x.start(OWNER, &line, &x.a).await,
        (409, json!("device_fixed"))
    );
    assert_eq!(x.on_line(OWNER, &line, "stop", json!({})).await.0, 204);
    assert_eq!(x.wait_of(&call).await, "stopped");
    let m = x.wake_meta(&line).await;
    assert_eq!(m["deviceWait"]["ended"], "stopped");
    assert!(m["canceledAt"].is_string(), "{m}");
    assert_eq!(
        x.on_line(OWNER, &line, "stop", json!({})).await.1,
        "wait_over"
    );
    x.live(&x.b, true).await;
    x.sweep().await;
    assert_eq!(x.wakes(&line).await, "");
}

#[tokio::test]
async fn moving_checks_the_call_again_and_settles_the_open_question() {
    let Some(x) = waiting().await else { return };
    x.prefer(None, None).await;
    let (call, line) = x.parked(&x.b).await;
    run(
        &x.pool,
        "update device_wait set ask_at = now() where call_id = $1::uuid",
        &[&call],
    )
    .await;
    x.sweep().await;
    let card = one(
        &x.pool,
        "select card_id::text from device_wait where call_id = $1::uuid",
        &[&call],
    )
    .await;
    assert_eq!(x.start(OWNER, &line, &x.a).await.0, 204);
    let with = one(
        &x.pool,
        "select meta->'ask'->>'answeredWith' from message where id = $1::uuid",
        &[&card],
    )
    .await;
    assert_eq!(with, "release");
    // 부른 글이 지워졌으면 눌러도 시작하지 않는다.
    let (call, line) = x.parked(&x.b).await;
    run(
        &x.pool,
        "update message set deleted_at = now() where id = $1::uuid",
        &[&call],
    )
    .await;
    assert_eq!(x.start(OWNER, &line, &x.a).await.1, "wait_over");
    assert_eq!(x.wait_of(&call).await, "gone");
    assert_eq!(x.wakes(&line).await, "");
    // 스위치가 꺼지면 길도 닫힌다.
    let (_, line) = x.parked(&x.b).await;
    x.switch("off").await;
    assert_eq!(x.start(OWNER, &line, &x.a).await.1, "device_pick_off");
    assert_eq!(
        x.on_line(OWNER, &line, "", Value::Null).await.1,
        "device_pick_off"
    );
}

#[tokio::test]
async fn stopping_while_it_starts_tells_the_truth() {
    let Some(x) = waiting().await else { return };
    x.prefer(None, None).await;
    for n in 0..12 {
        let (call, line) = x.parked(&x.b).await;
        let (started, stopped) = tokio::join!(
            x.start(OWNER, &line, &x.a),
            x.on_line(OWNER, &line, "stop", json!({}))
        );
        let end = x.wait_of(&call).await;
        let want = if end == "fired" {
            (204, 409)
        } else {
            (409, 204)
        };
        assert_eq!((started.0, stopped.0), want, "{n} {end}");
        assert!(end == "fired" || end == "stopped", "{end}");
        let stops = one(&x.pool, "select count(*)::text from audit_log where action = 'device.wait_stop' and target = $1", &[&line]).await;
        assert_eq!(stops, if end == "fired" { "0" } else { "1" }, "{n}");
    }
}

#[tokio::test]
async fn a_question_without_that_choice_closes_when_the_work_moves() {
    let Some(x) = waiting().await else { return };
    // 「여기서만」 일 때 선 물음에는 「다른 기기에서 시작」 이 없다.
    let call = x.post(OTHER, None).await;
    x.sweep().await;
    run(
        &x.pool,
        "update device_wait set ask_at = now() where call_id = $1::uuid",
        &[&call],
    )
    .await;
    x.sweep().await;
    let card = one(
        &x.pool,
        "select card_id::text from device_wait where call_id = $1::uuid",
        &[&call],
    )
    .await;
    let line = x.line_of(&call).await;
    // 그 기기가 막 켜졌어도 다른 기기로는 못 옮기고, 일도 닫히지 않는다.
    x.live(&x.b, true).await;
    assert_eq!(
        x.start(OWNER, &line, &x.a).await,
        (409, json!("device_fixed"))
    );
    assert_eq!(x.wait_of(&call).await, "open");
    x.live(&x.b, false).await;
    x.prefer(None, None).await;
    assert_eq!(x.start(OWNER, &line, &x.a).await.0, 204);
    let ask = "select concat_ws(',', coalesce(meta->'ask'->>'answeredWith', '-'), meta->'ask'->>'closedReason') from message where id = $1::uuid";
    assert_eq!(one(&x.pool, ask, &[&card]).await, "-,expired");
}

#[tokio::test]
async fn a_waiting_thread_reads_as_waiting() {
    let Some(x) = waiting().await else { return };
    let call = x.post(OWNER, None).await;
    x.sweep().await;
    let status = || async {
        let mut c = x.pool.acquire().await.unwrap();
        let (_, f) = harkroom_server::loops::thread_status::read_facts(&mut c, &call)
            .await
            .unwrap()
            .unwrap();
        let d = harkroom_server::loops::thread_status::decide(&f, None).unwrap();
        (d.status, d.reason)
    };
    assert_eq!(status().await, ("waiting", Some("device_wait".into())));
    let wakes = |token: &'static str, q: &'static str| {
        let pool = x.pool.clone();
        async move {
            let app = axum::Router::new()
                .route(
                    "/agent-wakes",
                    axum::routing::get(harkroom_server::core::agent_wakes_read::agent_wakes),
                )
                .with_state(std::sync::Arc::new(pool.clone()))
                .layer(axum::middleware::from_fn_with_state(
                    AuthPools {
                        read: pool.clone(),
                        write: Some(pool),
                    },
                    harkroom_server::auth::layer,
                ));
            let base = format!("http://{}", common::serve(app).await);
            let bearer = format!("Bearer {token}");
            let (_, _, b) = common::send(
                &base,
                axum::http::Method::GET,
                &format!("/agent-wakes{q}"),
                &[("authorization", bearer.as_str())],
                "",
            )
            .await;
            serde_json::from_str::<Value>(&b).unwrap()["wakes"]
                .as_array()
                .unwrap()
                .clone()
        }
    };
    let mine = wakes(OWNER, "").await;
    assert_eq!(mine.len(), 1, "{mine:?}");
    assert_eq!(
        (&mine[0]["deviceWait"], &mine[0]["threadRootId"]),
        (&json!(true), &json!(call))
    );
    assert!(wakes(OTHER, "").await.is_empty());
    assert_eq!(wakes(OTHER, "?scope=visible").await.len(), 1);
    x.live(&x.b, true).await;
    x.sweep().await;
    assert_ne!(status().await.1, Some("device_wait".into()));
    assert!(wakes(OWNER, "").await.is_empty());
}

// ── 되돌린 임대·기기 넘김과 함께 ──

use harkroom_server::core::operator_hub::set_process_hub;
use harkroom_server::core::turn_lease::{Issued, enable_handback, issue_with};

impl X {
    async fn leased(&self, op: &str, cause: &str) -> Issued {
        match issue(&self.pool, &self.bot, op, cause, None).await.unwrap() {
            Issue::Ok(l) => l,
            other => panic!("no lease: {other:?}"),
        }
    }

    /// 실제 길(`POST /agent/turn-leases/{id}/end`)로 `a` 의 오퍼레이터가 임대를 끝낸다.
    async fn end_by_route(&self, lease: &Issued, handed_back: bool) -> u16 {
        let r = harkroom_server::core::turn_lease_routes::routes(
            harkroom_server::core::turn_lease_routes::LeaseState {
                write: self.pool.clone(),
                trust: std::sync::Arc::new(harkroom_server::trust_proxy::parse(None).unwrap()),
            },
            AuthPools {
                read: self.pool.clone(),
                write: Some(self.pool.clone()),
            },
            std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        let base = format!("http://{}", common::serve(r.router).await);
        let mut body = json!({ "token": lease.token });
        if handed_back {
            body["handedBack"] = json!(true);
        }
        let (s, _, _) = common::send(
            &base,
            axum::http::Method::POST,
            &format!("/agent/turn-leases/{}/end", lease.lease_id),
            &[
                ("authorization", "Bearer hkop_dp-a"),
                ("x-harkroom-agent", self.bot.as_str()),
                ("content-type", "application/json"),
            ],
            &body.to_string(),
        )
        .await;
        s.as_u16()
    }

    /// 도는 턴이 `b` 로 옮기는 예약을 걸었다 — 예약 줄의 글 id.
    async fn moving(&self, root: &str, lease: &str) -> String {
        let line = one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
             values ($1::uuid, $2::uuid, 'go', 'user', $3::uuid, '{\"kind\":\"wake\",\"wake\":{}}') returning id::text",
            &[&self.ch, &self.bot, root],
        )
        .await;
        run(&self.pool, "insert into agent_wake(account_id, channel_id, message_id, wake_at) values ($1::uuid, $2::uuid, $3::uuid, now())", &[&self.bot, &self.ch, &line]).await;
        self.pick(&line, &[&self.b], Some(lease)).await;
        line
    }

    async fn moved(&self, line: &str) -> String {
        wake_loop::sweep(&self.pool).await.unwrap();
        one(&self.pool, "select case when fired_at is not null then 'fired' when canceled_at is not null then 'canceled' else 'waiting' end from agent_wake where message_id = $1::uuid", &[line]).await
    }
}

/// 되돌린 부름은 끝난 것이 아니다 — 다음 러너가 이어 도는 사이 옮기는 예약이 울리면 같은 일이 두 기기에서 돈다.
#[tokio::test]
async fn a_handed_back_turn_does_not_fire_its_move() {
    let Some(x) = setup().await else { return };
    enable_handback();
    run(
        &x.pool,
        "update operator set token_hash = $2 where id = $1::uuid",
        &[&x.a, &hash_token("hkop_dp-a")],
    )
    .await;

    // 보통 끝은 전처럼 울린다.
    let m = x.call(None).await;
    let lease = x.leased(&x.a, &m).await;
    let line = x.moving(&m, &lease.lease_id).await;
    assert_eq!(x.moved(&line).await, "waiting");
    assert_eq!(x.end_by_route(&lease, false).await, 204);
    assert_eq!(x.moved(&line).await, "fired");

    let m = x.call(None).await;
    let lease = x.leased(&x.a, &m).await;
    let line = x.moving(&m, &lease.lease_id).await;
    assert_eq!(x.end_by_route(&lease, true).await, 204);
    assert_eq!(
        x.moved(&line).await,
        "waiting",
        "되돌리기는 정상 끝이 아니다"
    );
    // 다음 러너가 그 부름을 이어받아 끝내도, 앞 임대에 걸린 예약은 울리지 않고 접힌다.
    let next = x.leased(&x.a, &m).await;
    assert_eq!(x.end_by_route(&next, false).await, 204);
    assert_eq!(x.moved(&line).await, "waiting");
    run(
        &x.pool,
        "update secret_turn_lease set ended_at = now() - interval '3 minutes' where id = $1::uuid",
        &[&lease.lease_id],
    )
    .await;
    assert_eq!(x.moved(&line).await, "canceled");
}

/// 앞 기기의 러너가 끝난 것을 확인해 넘길 수 있는 임대도, 그 부름이 갈 기기로만 넘어간다. 거절은 앞 임대를 건드리지 않는다.
#[tokio::test]
async fn a_lease_is_handed_over_only_to_the_picked_device() {
    let Some(x) = setup().await else { return };
    enable_handback();
    let hub = OperatorHub::new();
    set_process_hub(hub.clone());
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let reg = hub.add_operator(&x.a, tx);
    hub.on_operator_message(
        &reg,
        r#"{"type":"hello","protocol":1,"capabilities":{},"runners":[],"sessions":[]}"#,
    );
    let ask = |op: String, m: String| {
        let x = &x;
        async move {
            issue_with(&x.pool, &x.bot, &op, &m, Some("h2"), true)
                .await
                .unwrap()
        }
    };
    let turned_away =
        |i: &Issue| matches!(i, Issue::NoClaim { refused, .. } if refused.reason == "device_pick");

    for to_b in [false, true] {
        // 임대가 나간 뒤에 기기가 정해졌다.
        let m = x.call(None).await;
        let lease = x.leased(&x.a, &m).await;
        run(
            &x.pool,
            "update secret_turn_lease set last_renewed_at = now() - interval '7 minutes' where id = $1::uuid",
            &[&lease.lease_id],
        )
        .await;
        run(
            &x.pool,
            "insert into agent_thread_claim(agent_id, channel_id, thread_root_id, work_key, holder, expires_at, operator_id) \
             values ($1::uuid, $2::uuid, $3::uuid, '', 'h2', now() + interval '90 seconds', $4::uuid)",
            &[&x.bot, &x.ch, &m, &x.b],
        )
        .await;
        x.pick(&m, &[if to_b { &x.b } else { &x.a }], None).await;
        let got = ask(x.b.clone(), m.clone()).await;
        let prior = one(
            &x.pool,
            "select (ended_at is null)::text from secret_turn_lease where id = $1::uuid",
            &[&lease.lease_id],
        )
        .await;
        if to_b {
            let Issue::Ok(i) = got else {
                panic!("expected a lease, got {got:?}")
            };
            assert_eq!(i.reissue.unwrap().via, "device_handover");
            assert_eq!(prior, "false");
        } else {
            assert!(turned_away(&got), "{got:?}");
            assert_eq!(prior, "true", "거절하면 앞 임대가 그대로다");
            // 정한 기기는 제 임대를 다시 받는다 — 어느 기기도 못 받는 부름이 되지 않는다.
            let again = ask(x.a.clone(), m).await;
            assert!(matches!(again, Issue::Ok(_)), "{again:?}");
        }
    }

    // 되돌린 부름도 정한 기기만 이어받는다.
    let m = x.call(None).await;
    x.pick(&m, &[&x.a], None).await;
    let lease = x.leased(&x.a, &m).await;
    assert!(
        harkroom_server::core::turn_lease::hand_back(
            &x.pool,
            &lease.lease_id,
            &lease.token,
            &x.bot
        )
        .await
        .unwrap()
    );
    let b = ask(x.b.clone(), m.clone()).await;
    assert!(turned_away(&b), "{b:?}");
    let a = ask(x.a.clone(), m).await;
    assert!(matches!(a, Issue::Ok(_)), "{a:?}");
}
