//! 소유자 쪽 기억 지키기(`HARKROOM_OWNER_MEMORY`)를 실제 스키마에서 본다: 기억 도구는 이름 앞머리로 전부 · 시킨 사람을 모르면 남이 부르거나 글을 쓴 스레드에서만 닫힘 ·
//! 폴 줄의 칸 · 밤 정리의 후보와 입력 · 회차가 스레드를 직접 읽는 길 · 꺼져 있으면 예전 그대로.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use harkroom_server::auth::{Account, Auth};
use harkroom_server::core::ask_sync::sync_ask_mirrors;
use harkroom_server::core::mcp::bg_claim::claim_with;
use harkroom_server::core::mcp::message_ask::SUPERSEDE_ASK_SQL;
use harkroom_server::core::mcp::route::{McpState, handle};
use harkroom_server::core::mcp::{TOOLS, inbox_poll};
use harkroom_server::core::owner_memory::{CODE, ROUND_CODE, WITHHELD_FIELD, refuse_round_read};
use harkroom_server::core::switches;
use harkroom_server::loops::bg_produce::{Tick, produce_distill_with};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn exec(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

struct Env {
    pool: PgPool,
    state: McpState,
    ch: String,
    op: String,
    agent: String,
}

impl Env {
    async fn post(&self, author: &str, body: &str, root: &str) -> String {
        one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind, thread_root_id) \
             values ($1::uuid, $2::uuid, $3, 'user', nullif($4, '')::uuid) returning id::text",
            &[&self.ch, author, body, root],
        )
        .await
    }

    /// 끝난 턴 하나 — `principal` 이 비면 시킨 사람을 모르는 임대다.
    async fn turn(&self, cause: &str, root: &str, principal: &str) {
        exec(
            &self.pool,
            "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                            expires_at, ended_at, principal_account_id) \
             values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now(), now(), nullif($6, '')::uuid)",
            &[&self.agent, &self.op, cause, &self.ch, root, principal],
        )
        .await;
    }

    async fn done(&self, root: &str) {
        exec(
            &self.pool,
            "insert into thread_status (root_id, status, emoji, account_id, updated_at) \
             values ($1::uuid, 'done', '✅', $2::uuid, now() - interval '25 hours')",
            &[root, &self.agent],
        )
        .await;
    }

    fn me(&self) -> Account {
        Account {
            id: self.agent.clone(),
            handle: "om_agent".into(),
            display_name: "a".into(),
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }

    /// `POST /mcp` 로 도구 하나를 부른 답 본문.
    async fn call(&self, cause: Option<&str>, tool: &str, args: Value) -> String {
        let rpc = json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":tool,"arguments":args}});
        let mut req = axum::http::Request::post("/mcp")
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json");
        if let Some(c) = cause {
            req = req.header("x-harkroom-cause", c);
        }
        let mut req = req.body(Body::from(rpc.to_string())).unwrap();
        req.extensions_mut().insert(Auth {
            account: Some(self.me()),
            ..Default::default()
        });
        let res = handle(
            State(self.state.clone()),
            ConnectInfo("127.0.0.1:9".parse().unwrap()),
            req,
        )
        .await;
        let b = res.into_body().collect().await.unwrap().to_bytes();
        String::from_utf8_lossy(&b).into_owned()
    }

    async fn withheld(&self, message: &str) -> Option<Value> {
        let text = inbox_poll::answer(&self.pool, &self.me(), &json!({}))
            .await
            .unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        let v: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["messageId"] == message)
            .unwrap()
            .get(WITHHELD_FIELD)
            .cloned()
    }

    async fn wake(&self, message: &str, reason: &str) {
        exec(
            &self.pool,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
             values ('human_post', $1::uuid, $2::uuid, $3, nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
            &[&self.agent, message, reason],
        )
        .await;
    }

    async fn switch(&self, value: &str) {
        exec(
            &self.pool,
            "insert into switch_value (key, scope, value) values ('HARKROOM_OWNER_MEMORY', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
            &[value],
        )
        .await;
        switches::reload(&self.pool).await.unwrap();
    }
}

async fn setup(url: &str) -> (Env, String, String) {
    let pool = PgPool::connect(url).await.unwrap();
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let alice = one(&pool, HUMAN, &["om_alice"]).await;
    let bob = one(&pool, HUMAN, &["om_bob"]).await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('om_agent', 'a', 'agent') returning id::text",
        &[],
    )
    .await;
    exec(
        &pool,
        "insert into agent_config(account_id, instructions, owner_account_id, bg_enabled, harness) \
         values ($1::uuid, '', $2::uuid, true, 'claude-code')",
        &[&agent, &alice],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'om-op', md5(random()::text)) returning id::text",
        &[&alice],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ('om', 'standard', 'public', $1::uuid) returning id::text",
        &[&alice],
    )
    .await;
    let writes = harkroom_server::core::mcp::writes::McpWrites {
        memory: Some(pool.clone()),
        memory_body: Some(pool.clone()),
        leak: Some(std::sync::Arc::new(
            harkroom_server::core::leak_guard::LeakGuard::load(pool.clone())
                .await
                .unwrap(),
        )),
        ..Default::default()
    };
    writes
        .presence
        .set(harkroom_server::core::relay_live::PresenceMark::new(
            pool.clone(),
            None,
            std::sync::Arc::new(|_, _| {}),
        ))
        .ok()
        .unwrap();
    let state = McpState {
        pool: pool.clone(),
        writes,
    };
    let env = Env {
        pool,
        state,
        ch,
        op,
        agent,
    };
    (env, alice, bob)
}

#[tokio::test]
async fn memory_tools_and_poll_follow_who_asked() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let (env, alice, bob) = setup(&url).await;
    let mine = env.post(&alice, "x", "").await;
    env.turn(&mine, &mine, &alice).await;
    let theirs = env.post(&bob, "x", "").await;
    env.turn(&theirs, &theirs, &bob).await;
    // 시킨 사람을 모르는 턴 — 소유자의 글뿐인 스레드와, 남의 글이 있는 스레드.
    let unknown = env.post(&alice, "x", "").await;
    env.turn(&unknown, &unknown, "").await;
    let doubtful = env.post(&bob, "x", "").await;
    env.turn(&doubtful, &doubtful, "").await;
    let set = json!({"slug":"mem/a","value":"SAVED","kind":"topic"});

    // 꺼짐 — 누가 시켰든 예전 그대로.
    let r = env.call(Some(&theirs), "memory.set", set.clone()).await;
    assert!(!r.contains(CODE), "{r}");
    let r = env
        .call(Some(&theirs), "memory.get", json!({"slug":"mem/a"}))
        .await;
    assert!(r.contains("SAVED"), "{r}");
    env.wake(&theirs, "mention").await;
    assert_eq!(env.withheld(&theirs).await, None);

    env.switch("on").await;
    // 등록된 `memory.*` 도구 전부 — 인자가 어떻든 먼저 거절한다.
    let tools: Vec<&str> = TOOLS
        .iter()
        .map(|t| t.name)
        .filter(|n| n.starts_with("memory."))
        .collect();
    assert!(tools.len() >= 12, "{tools:?}");
    let args = |t: &str| match t {
        "memory.get" | "memory.archive" | "memory.unarchive" | "memory.revisions" => {
            json!({"slug":"mem/a"})
        }
        "memory.set" => json!({"slug":"mem/a","value":"CHANGED","kind":"topic"}),
        "memory.search" => json!({"query":"SAVED"}),
        "memory.recalled" => json!({"slugs":["mem/a"]}),
        "memory.lease" => json!({"action":"acquire"}),
        "memory.merge" => {
            json!({"into":"mem/b","from":["mem/a"],"value":"CHANGED","kind":"topic"})
        }
        "memory.restore" => json!({"slug":"mem/a","revisionId":1}),
        _ => json!({}),
    };
    for t in &tools {
        for no in [&theirs, &doubtful] {
            let r = env.call(Some(no), t, args(t)).await;
            assert!(r.contains(CODE), "{t}: {r}");
        }
        for ok in [Some(mine.as_str()), Some(unknown.as_str()), None] {
            // 쓰는 도구는 값을 바꾸니 읽기만 본다.
            if matches!(*t, "memory.get" | "memory.list" | "memory.search") {
                let r = env.call(ok, t, args(t)).await;
                assert!(r.contains("mem/a") || r.contains("SAVED"), "{t}: {r}");
            }
        }
    }
    let v = one(
        &env.pool,
        "select string_agg(slug || '=' || value, ',') from agent_memory where account_id = $1::uuid",
        &[&env.agent],
    )
    .await;
    assert_eq!(v, "mem/a=SAVED");
    let r = env
        .call(Some(&mine), "memory.set", args("memory.set"))
        .await;
    assert!(!r.contains(CODE), "{r}");

    // 폴 — 남이 시킨 부름에만 칸이 선다. 에이전트가 이어 부른 일은 처음 시킨 사람을 따른다.
    assert_eq!(env.withheld(&theirs).await, Some(json!(true)));
    let peer = one(
        &env.pool,
        "insert into account(handle, display_name, kind) values ('om_peer', 'p', 'agent') returning id::text",
        &[],
    )
    .await;
    for (who, want) in [(&alice, None), (&bob, Some(json!(true)))] {
        let m = env.post(&peer, "x", "").await;
        exec(
            &env.pool,
            "update message set principal_account_id = $2::uuid where id = $1::uuid",
            &[&m, who],
        )
        .await;
        env.wake(&m, "mention").await;
        assert_eq!(env.withheld(&m).await, want);
    }
    let m = env.post(&alice, "x", "").await;
    env.wake(&m, "mention").await;
    assert_eq!(env.withheld(&m).await, None);
    let m = env.post(&env.agent, "x", "").await;
    env.wake(&m, "wake").await;
    assert_eq!(env.withheld(&m).await, None);

    // 모르는 부름 — 남이 부른 적 있는 스레드에서만 싣지 않는다. 도구도 임대가 없을 때 같은 답이다.
    for (root, want) in [(&mine, None), (&theirs, Some(json!(true)))] {
        let m = env.post(&env.agent, "x", root).await;
        env.wake(&m, "wake").await;
        assert_eq!(env.withheld(&m).await, want);
        let r = env
            .call(Some(&m), "memory.get", json!({"slug":"mem/a"}))
            .await;
        assert_eq!(r.contains(CODE), want.is_some(), "{r}");
    }
    // 모르는 부름이 처음인 스레드 — 앞선 턴이 없어도 글쓴이로 가른다: 자동화가 사람 이름으로 낸 글과, 시킨 사람이 안 적힌 에이전트 글.
    let mut peers = vec![];
    for (handle, owner) in [("om_ours", &alice), ("om_theirs", &bob)] {
        let p = one(
            &env.pool,
            "insert into account(handle, display_name, kind) values ($1, 'p', 'agent') returning id::text",
            &[handle],
        )
        .await;
        exec(
            &env.pool,
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&p, owner],
        )
        .await;
        peers.push(p);
    }
    for (who, reason, closed) in [
        (&bob, "automation", true),
        (&peers[1], "mention", true),
        (&alice, "automation", false),
        (&peers[0], "mention", false),
    ] {
        let m = env.post(who, "x", "").await;
        if reason == "automation" {
            exec(
                &env.pool,
                "update message set meta = '{\"automation\":{}}' where id = $1::uuid",
                &[&m],
            )
            .await;
        }
        env.wake(&m, reason).await;
        let asked = harkroom_server::core::assign_principal::principals(
            &env.pool,
            &env.agent,
            std::slice::from_ref(&m),
        )
        .await
        .unwrap();
        assert_eq!(asked[&m], None, "{reason}");
        assert_eq!(env.withheld(&m).await.is_some(), closed, "{reason}");
        let r = env
            .call(Some(&m), "memory.get", json!({"slug":"mem/a"}))
            .await;
        assert_eq!(r.contains(CODE), closed, "{reason}: {r}");
    }
    // 깨움이 닫혀 원인을 더 못 읽어도 답은 그대로다 — 소유자의 다른 에이전트가 이어 부른 글은 처음 시킨 사람으로 가른다.
    for (who, asked, closed) in [
        (&bob, "", true),
        (&alice, "", false),
        (&peers[0], bob.as_str(), true),
        (&peers[0], alice.as_str(), false),
    ] {
        let m = env.post(who, "x", "").await;
        exec(
            &env.pool,
            "update message set principal_account_id = nullif($2, '')::uuid where id = $1::uuid",
            &[&m, asked],
        )
        .await;
        env.wake(&m, "mention").await;
        for state in ["pending", "done"] {
            exec(
                &env.pool,
                "update wake set state = $2 where message_id = $1::uuid",
                &[&m, state],
            )
            .await;
            let r = env
                .call(Some(&m), "memory.get", json!({"slug":"mem/a"}))
                .await;
            assert_eq!(r.contains(CODE), closed, "{state}: {r}");
        }
    }
    // 시킨 사람을 모르는 부름 — 소유자의 다른 에이전트가 세운 카드의 답한 이, 글에 적힌 계산 결과로도 가른다.
    for (card, asked, closed) in [
        (Some(&bob), None, true),
        (Some(&alice), None, false),
        (None, Some(""), true),
        (None, Some(bob.as_str()), true),
        (None, Some(alice.as_str()), false),
        (None, None, false),
    ] {
        let root = env.post(&alice, "x", "").await;
        if let Some(by) = card {
            let c = env.post(&peers[0], "card", &root).await;
            exec(
                &env.pool,
                "update message set meta = jsonb_build_object('kind', 'ask', 'ask', jsonb_build_object('answeredBy', $2)) \
                  where id = $1::uuid",
                &[&c, by],
            )
            .await;
        }
        let m = env.post(&peers[0], "x", &root).await;
        if let Some(who) = asked {
            exec(
                &env.pool,
                "update message set shadow_principal_id = nullif($2, '')::uuid, shadow_principal_branch = 'ask' \
                  where id = $1::uuid",
                &[&m, who],
            )
            .await;
        }
        env.wake(&m, "mention").await;
        assert_eq!(
            env.withheld(&m).await.is_some(),
            closed,
            "{card:?} {asked:?}"
        );
        // 임대가 없을 때와, 시킨 사람이 빈 임대일 때가 같다.
        for leased in [false, true] {
            if leased {
                env.turn(&m, &root, "").await;
            }
            let r = env
                .call(Some(&m), "memory.get", json!({"slug":"mem/a"}))
                .await;
            assert_eq!(r.contains(CODE), closed, "{card:?} {asked:?} {leased}: {r}");
        }
    }
    // 글로 답해 닫힌 카드 — 답한 이는 `closedBy` 에만 적힌다. 카드로 바로 깬 턴, 이 에이전트의 카드 뒤, 다른 에이전트의 카드 뒤가 같다.
    for (by, reason, closed) in [
        (&bob, "replied", true),
        (&alice, "replied", false),
        (&bob, "declined", false),
        (&bob, "held", false),
    ] {
        for (asker, direct) in [(&env.agent, true), (&env.agent, false), (&peers[0], false)] {
            let root = env.post(&alice, "x", "").await;
            let c = env.post(asker, "card", &root).await;
            exec(
                &env.pool,
                "update message set meta = jsonb_build_object('kind', 'ask', 'ask', \
                   jsonb_build_object('closedReason', $2, 'closedBy', $3)) where id = $1::uuid",
                &[&c, reason, by],
            )
            .await;
            let m = if direct {
                c
            } else {
                env.post(&peers[0], "x", &root).await
            };
            env.wake(&m, "mention").await;
            assert_eq!(
                env.withheld(&m).await.is_some(),
                closed,
                "{by} {reason} {direct}"
            );
            for leased in [false, true] {
                if leased {
                    env.turn(&m, &root, "").await;
                }
                let r = env
                    .call(Some(&m), "memory.get", json!({"slug":"mem/a"}))
                    .await;
                assert_eq!(
                    r.contains(CODE),
                    closed,
                    "{by} {reason} {direct} {leased}: {r}"
                );
            }
        }
    }
    // 글로 답해 닫힌 카드를 새 카드로 대체해도 답한 이는 남는다 — 그 카드의 스레드도, 그때 따라 닫힌 거울 카드의 스레드도 같다.
    for (by, reason, closed) in [
        (bob.as_str(), "replied", true),
        ("", "replied", true),
        (alice.as_str(), "replied", false),
        (bob.as_str(), "held", false),
    ] {
        let root = env.post(&alice, "x", "").await;
        let far = env.post(&alice, "x", "").await;
        let (c, new) = (
            env.post(&env.agent, "card", &root).await,
            env.post(&env.agent, "new", &root).await,
        );
        let mirror = env.post(&env.agent, "mirror", &far).await;
        exec(
            &env.pool,
            "update message set meta = jsonb_build_object('kind', 'ask', 'ask', jsonb_strip_nulls( \
               jsonb_build_object('closedAt', '2026-01-01T00:00:00Z', 'closedReason', $2, 'closedBy', nullif($3, '')))) where id = $1::uuid",
            &[&c, reason, by],
        )
        .await;
        exec(
            &env.pool,
            "update message set meta = jsonb_build_object('kind', 'ask', 'ask', jsonb_build_object('mirrorOf', $2)) where id = $1::uuid",
            &[&mirror, &c],
        )
        .await;
        exec(&env.pool, SUPERSEDE_ASK_SQL, &[&c, &new, &env.agent]).await;
        let mut conn = env.pool.acquire().await.unwrap();
        sync_ask_mirrors(&mut conn, "test", &c).await.unwrap();
        drop(conn);
        for (card, root) in [(&c, &root), (&mirror, &far)] {
            let ask: Value =
                sqlx::query_scalar("select meta->'ask' from message where id = $1::uuid")
                    .bind(card)
                    .fetch_one(&env.pool)
                    .await
                    .unwrap();
            assert_eq!(ask["closedReason"], "superseded", "{ask}");
            assert_eq!(ask["closedBy"], env.agent.as_str(), "{ask}");
            assert_eq!(
                ask.get("repliedBy").and_then(Value::as_str),
                (reason == "replied").then_some(by),
                "{ask}"
            );
            let m = env.post(&peers[0], "x", root).await;
            env.wake(&m, "mention").await;
            assert_eq!(env.withheld(&m).await.is_some(), closed, "{by} {reason}");
        }
    }
    // 답한 이를 남기기 전에 대체된 카드 — 답 글이 있으면 답한 이를 모르는 것이고, 없으면 답이 없던 카드다.
    for (reply, closed) in [(bob.as_str(), true), ("", false)] {
        let root = env.post(&alice, "x", "").await;
        let c = env.post(&env.agent, "card", &root).await;
        exec(
            &env.pool,
            "update message set meta = jsonb_build_object('kind', 'ask', 'ask', jsonb_strip_nulls( \
               jsonb_build_object('closedReason', 'superseded', 'closedBy', $2, 'replyMessageId', nullif($3, '')))) where id = $1::uuid",
            &[&c, &env.agent, reply],
        )
        .await;
        let m = env.post(&peers[0], "x", &root).await;
        env.wake(&m, "mention").await;
        assert_eq!(env.withheld(&m).await.is_some(), closed, "{reply}");
        let r = env
            .call(Some(&m), "memory.get", json!({"slug":"mem/a"}))
            .await;
        assert_eq!(r.contains(CODE), closed, "{reply}: {r}");
    }
    // 임대 없는 턴 — 원인 글에서 시킨 사람을 읽는다. 소유자가 시킨 일은 남이 부른 스레드에서도 열린다.
    for (who, root, closed) in [
        (&alice, &theirs, false),
        (&bob, &mine, true),
        (&bob, &String::new(), true),
    ] {
        let m = env.post(who, "x", root).await;
        env.wake(&m, "mention").await;
        let r = env
            .call(Some(&m), "memory.get", json!({"slug":"mem/a"}))
            .await;
        assert_eq!(r.contains(CODE), closed, "{r}");
        assert_eq!(env.withheld(&m).await.is_some(), closed);
    }
    // 없는 글을 원인으로 대면 판정하지 못해 닫는다.
    let r = env
        .call(
            Some("00000000-0000-4000-8000-000000000000"),
            "memory.get",
            json!({"slug":"mem/a"}),
        )
        .await;
    assert!(!r.contains("SAVED") && r.contains("internal"), "{r}");
}

#[tokio::test]
async fn nightly_distill_reads_only_the_owner_side() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let (env, alice, bob) = setup(&url).await;
    // ① 소유자만 부른 스레드 — bob 은 글만 썼다. ② bob 이 부른 스레드. ③ 시킨 사람을 모르는 턴 + bob 의 글. ④ 모르는 턴 + 소유자 글과
    // 소유자의 다른 에이전트 글. ⑤ 모르는 턴 + 소유자가 다른 에이전트의 글.
    let mut roots = vec![];
    for (i, asker) in [&alice, &bob].into_iter().enumerate() {
        let r = env.post(asker, &format!("ASK{i}"), "").await;
        env.turn(&r, &r, asker).await;
        roots.push(r);
    }
    for i in 2..5 {
        let r = env.post(&alice, &format!("ASK{i}"), "").await;
        env.turn(&r, &r, "").await;
        roots.push(r);
    }
    env.post(&bob, "BOB_SAID", &roots[0]).await;
    env.post(&bob, "BOB_SAID", &roots[2]).await;
    for (handle, owner, root) in [("om_ours", &alice, 3), ("om_theirs", &bob, 4)] {
        let peer = one(
            &env.pool,
            "insert into account(handle, display_name, kind) values ($1, 'p', 'agent') returning id::text",
            &[handle],
        )
        .await;
        exec(
            &env.pool,
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&peer, owner],
        )
        .await;
        env.post(&peer, "PEER_SAID", &roots[root]).await;
    }
    // ⑥ 소유자만 불렀고 소유자가 다른 에이전트가 글을 썼다.
    let r = env.post(&alice, "ASK5", "").await;
    env.turn(&r, &r, &alice).await;
    let peer = one(
        &env.pool,
        "select id::text from account where handle = 'om_theirs'",
        &[],
    )
    .await;
    env.post(&peer, "PEER_SAID", &r).await;
    roots.push(r);
    for r in &roots {
        env.post(&env.agent, "REPORT", r).await;
        env.done(r).await;
    }
    let mut tick = Tick::read(&env.pool).await.unwrap();
    tick.kst_hour = 4;
    let queued = async |owner_only: bool| -> Vec<String> {
        exec(&env.pool, "delete from bg_job", &[]).await;
        produce_distill_with(&env.pool, &tick, true, None, owner_only)
            .await
            .unwrap();
        let v = one(&env.pool, "select input::text from bg_job", &[]).await;
        let v: Value = serde_json::from_str(&v).unwrap();
        let mut t: Vec<String> = serde_json::from_value(v["threadIds"].clone()).unwrap();
        t.sort();
        t
    };
    let sorted = |ix: &[usize]| {
        let mut v: Vec<String> = ix.iter().map(|i| roots[*i].clone()).collect();
        v.sort();
        v
    };
    assert_eq!(queued(true).await, sorted(&[0, 3, 5]));
    // 끈 채 넣은 회차에는 여섯이 다 들어 있다 — 집을 때 다시 거른다.
    assert_eq!(queued(false).await, sorted(&[0, 1, 2, 3, 4, 5]));

    let noon_kst = 1_794_754_800_000 + 12 * 3_600_000;
    let claim = async |owner_only: bool| {
        exec(
            &env.pool,
            "update bg_job set status = 'queued', not_before = now() - interval '1 hour'",
            &[],
        )
        .await;
        claim_with(
            &env.pool, &env.pool, &env.agent, noon_kst, false, None, owner_only,
        )
        .await
        .unwrap()
    };
    let all = claim(false).await;
    assert!(all.contains("BOB_SAID") && all.contains("ASK1"), "{all}");
    let ours = claim(true).await;
    assert!(
        ours.contains("ASK0") && ours.contains("ASK3") && ours.contains("REPORT"),
        "{ours}"
    );
    for gone in [
        "BOB_SAID", "ASK1", "ASK2", "ASK4", &roots[1], &roots[2], &roots[4],
    ] {
        assert!(!ours.contains(gone), "{gone}: {ours}");
    }

    // 회차가 스레드를 직접 읽는 길 — 소유자의 글만 있는 스레드는 다 열리고, bob 의 글이 섞이면 글 읽기만, 남이 부른 스레드는 전부 닫힌다.
    for (i, tool, closed) in [
        (3, "message.read", false),
        (3, "thread.note", false),
        (0, "message.read", true),
        (0, "thread.note", false),
        (1, "message.read", true),
        (1, "thread.note", true),
        (2, "thread.plan", true),
        (4, "message.read", true),
        (5, "message.read", true),
        (5, "thread.note", false),
        (1, "memory.get", false),
    ] {
        let r = refuse_round_read(
            &env.pool,
            &env.agent,
            tool,
            &json!({ "threadRootId": roots[i] }),
        )
        .await;
        assert_eq!(
            r.is_some_and(|r| r.contains(ROUND_CODE)),
            closed,
            "{i} {tool}"
        );
    }
}
