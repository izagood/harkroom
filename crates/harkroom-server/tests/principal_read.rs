//! 읽기 범위(`HARKROOM_PRINCIPAL_READ`)를 실제 스키마에서 본다: 소유자 · 소유자의 다른 에이전트가 이어 부른 일 · 남 · 모름의 네 경우 ×
//! 채널·스레드·첨부를 짚는 도구와 여러 채널을 훑는 도구 · 미리보기 토큰 · 꺼져 있으면 예전 그대로.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use harkroom_server::auth::{Account, Auth};
use harkroom_server::core::mcp::route::{McpState, handle};
use harkroom_server::core::principal_read::{
    CODE, UNKNOWN_CODE, before as before_tool, hide_wakes, refuse_preview, render,
};
use harkroom_server::core::switches;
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
    op: String,
    agent: String,
}

/// 한 채널과 그 안의 스레드 머리·첨부.
struct Place {
    ch: String,
    root: String,
    att: String,
}

impl Env {
    async fn post(&self, ch: &str, author: &str, body: &str) -> String {
        one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, $3, 'user') returning id::text",
            &[ch, author, body],
        )
        .await
    }

    async fn attach(&self, message: &str) -> String {
        one(
            &self.pool,
            "insert into attachment(message_id, uploader_id, filename, content_type, size_bytes, storage_key, attached_at) \
             values (nullif($1, '')::uuid, $2::uuid, 'f.bin', 'application/zip', 10, gen_random_uuid()::text, now()) returning id::text",
            &[message, &self.agent],
        )
        .await
    }

    /// `members` 가 보는 채널 하나 — 공개면 비운다. 글·메모·계획판·첨부를 하나씩 둔다.
    async fn place(&self, name: &str, kind: &str, vis: &str, members: &[&str], by: &str) -> Place {
        let ch = one(
            &self.pool,
            "insert into channel(name, kind, visibility, created_by) values ($1, $2, $3, $4::uuid) returning id::text",
            &[name, kind, vis, by],
        )
        .await;
        for m in members {
            exec(
                &self.pool,
                "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
                &[&ch, m],
            )
            .await;
        }
        let root = self.post(&ch, by, &format!("needle-{name}")).await;
        exec(
            &self.pool,
            "insert into thread_note (account_id, thread_root_id, body) values ($1::uuid, $2::uuid, $3)",
            &[&self.agent, &root, &format!("note-{name}")],
        )
        .await;
        let doc = json!({"goal": format!("goal-{name}"), "groups": [], "steps": [
            {"id":"s1","title":"t","state":"done","links":[],"dependsOn":[]}]});
        self.plan(&ch, &root, &doc).await;
        let att = self.attach(&root).await;
        Place { ch, root, att }
    }

    async fn plan(&self, ch: &str, root: &str, doc: &Value) {
        exec(
            &self.pool,
            "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb) \
             on conflict (root_id) do update set doc = excluded.doc",
            &[root, ch, &doc.to_string()],
        )
        .await;
    }

    /// `cause` 로 난 임대 하나 — `principal` 이 비면 시킨 사람을 모른다. `live` 가 아니면 끝난 임대다.
    async fn turn(&self, cause: &str, ch: &str, principal: &str, live: bool) {
        exec(
            &self.pool,
            "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                            expires_at, ended_at, principal_account_id) \
             values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, now() + interval '5 minutes', \
                     case when $6 = 'live' then null else now() end, nullif($5, '')::uuid)",
            &[
                &self.agent,
                &self.op,
                cause,
                ch,
                principal,
                if live { "live" } else { "" },
            ],
        )
        .await;
    }

    /// 그 글이 에이전트를 깨운 줄.
    async fn wake(&self, message: &str) {
        exec(
            &self.pool,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
             values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
            &[&self.agent, message],
        )
        .await;
    }

    fn me(&self) -> Account {
        Account {
            id: self.agent.clone(),
            handle: "pr_agent".into(),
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

    async fn switch(&self, value: &str) {
        exec(
            &self.pool,
            "insert into switch_value (key, scope, value) values ('HARKROOM_PRINCIPAL_READ', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
            &[value],
        )
        .await;
        switches::reload(&self.pool).await.unwrap();
    }
}

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &[handle],
    )
    .await
}

/// (환경, 소유자 alice, 남 bob).
async fn setup(url: &str) -> (Env, String, String) {
    let pool = PgPool::connect(url).await.unwrap();
    let alice = human(&pool, "pr_alice").await;
    let bob = human(&pool, "pr_bob").await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('pr_agent', 'a', 'agent') returning id::text",
        &[],
    )
    .await;
    exec(
        &pool,
        "insert into agent_config(account_id, instructions, owner_account_id, harness) values ($1::uuid, '', $2::uuid, 'claude-code')",
        &[&agent, &alice],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'pr-op', md5(random()::text)) returning id::text",
        &[&alice],
    )
    .await;
    let writes = harkroom_server::core::mcp::writes::McpWrites {
        note: Some(pool.clone()),
        decision: Some(pool.clone()),
        plan_write: Some(pool.clone()),
        plan_read: true,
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
        op,
        agent,
    };
    (env, alice, bob)
}

/// 한 곳을 짚는 도구들의 부름.
fn aimed(p: &Place) -> Vec<(&'static str, Value)> {
    vec![
        ("message.read", json!({"channelId": p.ch})),
        (
            "message.read",
            json!({"channelId": p.ch, "threadRootId": p.root}),
        ),
        ("channel.doc", json!({"channelId": p.ch})),
        ("thread.note", json!({"threadRootId": p.root})),
        ("thread.plan", json!({"threadRootId": p.root})),
        (
            "thread.plan.item",
            json!({"threadRootId": p.root, "id": "s1", "handoff": "x"}),
        ),
        ("thread.decision", json!({"threadRootId": p.root})),
        (
            "thread.title",
            json!({"threadRootId": p.root, "title": "t"}),
        ),
        ("attachment.fetch", json!({"attachmentId": p.att})),
    ]
}

#[tokio::test]
async fn reads_are_what_agent_and_asker_both_see() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let (env, alice, bob) = setup(&url).await;
    let a = env.agent.clone();
    let open = env.place("open", "standard", "public", &[], &alice).await;
    let shared = env
        .place("shared", "standard", "private", &[&a, &bob], &alice)
        .await;
    let secret = env
        .place("secret", "standard", "private", &[&a, &alice], &alice)
        .await;
    let dm = env
        .place("dm", "dm", "private", &[&a, &alice], &alice)
        .await;
    let loose = env.attach("").await;
    // 이 계획판의 연결 그룹 하나는 bob 이 못 보는 스레드다.
    env.plan(
        &open.ch,
        &open.root,
        &json!({"goal":"goal-open","steps":[],"groups":[
            {"id":"g1","title":"seen","linkedRootId":shared.root,"dependsOn":[]},
            {"id":"g2","title":"gone","linkedRootId":secret.root,"dependsOn":[]}]}),
    )
    .await;
    // 공개 스레드의 장부에 비공개 채널 글을 근거로 한 줄이 있다.
    exec(
        &env.pool,
        "insert into thread_decision (thread_root_id, kind, source_message_id, span_start, span_end, label, author_id) \
         values ($1::uuid, 'directive', $2::uuid, 0, 6, 'label-secret', $3::uuid)",
        &[&open.root, &secret.root, &a],
    )
    .await;

    // 네 경우 — 소유자의 다른 에이전트가 이어 부른 일은 임대에 처음 시킨 사람(소유자)이 적힌다.
    let peer = one(
        &env.pool,
        "insert into account(handle, display_name, kind) values ('pr_peer', 'p', 'agent') returning id::text",
        &[],
    )
    .await;
    let mine = env.post(&open.ch, &alice, "x").await;
    env.turn(&mine, &open.ch, &alice, false).await;
    let relayed = env.post(&open.ch, &peer, "x").await;
    env.turn(&relayed, &open.ch, &alice, false).await;
    let theirs = env.post(&open.ch, &bob, "x").await;
    env.turn(&theirs, &open.ch, &bob, false).await;
    // 모름 — 소유자 쪽만 쓴 스레드의 둘과, 남이 쓴 스레드의 둘.
    let blank = env.post(&open.ch, &alice, "x").await;
    env.turn(&blank, &open.ch, "", false).await;
    let no_lease = env.post(&open.ch, &alice, "x").await;
    let blank_theirs = env.post(&open.ch, &bob, "x").await;
    env.turn(&blank_theirs, &open.ch, "", false).await;
    let no_lease_theirs = env.post(&open.ch, &bob, "x").await;

    let sweeps = [
        ("message.search", json!({"query":"needle"})),
        ("message.search", json!({"query":"needle","sort":"recent"})),
        ("channel.list", json!({})),
        ("thread.note.list", json!({})),
        ("thread.plan", json!({"threadRootId": open.root})),
        ("thread.decision", json!({"threadRootId": open.root})),
        ("grant.list", json!({})),
    ];
    let mut before = Vec::new();
    for (t, args) in &sweeps {
        before.push(env.call(Some(&theirs), t, args.clone()).await);
    }
    // 꺼짐 — bob 이 시켰어도 예전 그대로 다 보인다.
    assert!(before[0].contains("needle-secret") && before[0].contains("needle-dm"));
    assert!(before[5].contains("label-secret"), "{}", before[5]);
    for p in [&secret, &dm] {
        for (t, args) in aimed(p) {
            let r = env.call(Some(&theirs), t, args).await;
            assert!(!r.contains(CODE), "{t}: {r}");
        }
    }

    env.switch("on").await;
    // 소유자 · 소유자의 다른 에이전트 · 소유자 쪽만 쓴 스레드의 모름(원인 글 없음 · 임대 없음 · 빈 칸)은 한 글자도 안 바뀐다.
    for who in [
        Some(mine.as_str()),
        Some(relayed.as_str()),
        Some(blank.as_str()),
        Some(no_lease.as_str()),
        None,
    ] {
        for ((t, args), want) in sweeps.iter().zip(&before) {
            assert_eq!(&env.call(who, t, args.clone()).await, want, "{t}");
        }
        for p in [&open, &secret, &dm] {
            for (t, args) in aimed(p) {
                let r = env.call(who, t, args).await;
                assert!(!r.contains(CODE), "{t}: {r}");
            }
        }
        let r = env.call(who, "inbox.poll", json!({})).await;
        assert!(!r.contains(CODE), "{r}");
        let r = env
            .call(who, "attachment.fetch", json!({"attachmentId": loose}))
            .await;
        assert!(!r.contains(CODE), "{r}");
    }
    let mut m = String::new();
    render(&mut m);
    for why in ["no_cause", "no_lease", "blank"] {
        assert!(
            !m.contains(&format!("unknown_total{{reason=\"{why}\"}} 0\n")),
            "{m}"
        );
    }
    assert!(m.contains("refused_total 0\n"), "{m}");
    assert!(m.contains("refused_unknown_total 0\n"), "{m}");

    // 남이 쓴 스레드의 모름 — 어디를 짚든 거절한다.
    for who in [&blank_theirs, &no_lease_theirs] {
        for (tool, args) in aimed(&open).into_iter().chain(sweeps.iter().cloned()) {
            let r = env.call(Some(who), tool, args).await;
            assert!(
                r.contains(UNKNOWN_CODE) && !r.contains("needle"),
                "{tool}: {r}"
            );
        }
    }

    // 남 — 둘 다 보는 곳만 읽힌다.
    let t = Some(theirs.as_str());
    for p in [&open, &shared] {
        for (tool, args) in aimed(p) {
            let r = env.call(t, tool, args).await;
            assert!(!r.contains(CODE), "{tool}: {r}");
        }
    }
    for p in [&secret, &dm] {
        for (tool, args) in aimed(p) {
            let r = env.call(t, tool, args).await;
            assert!(
                r.contains(CODE) && !r.contains("needle") && !r.contains("note-"),
                "{tool}: {r}"
            );
        }
        // 보이는 채널에 못 보는 스레드를 붙여도, 못 보는 스레드에서 이어 와도 닫힌다.
        for (tool, args) in [
            (
                "message.read",
                json!({"channelId": open.ch, "threadRootId": p.root}),
            ),
            (
                "thread.continue",
                json!({"threadRootId": open.root, "fromRootId": p.root}),
            ),
        ] {
            let r = env.call(t, tool, args).await;
            assert!(r.contains(CODE), "{tool}: {r}");
        }
        let r = env
            .call(
                t,
                "message.search",
                json!({"query":"needle","channelId":p.ch}),
            )
            .await;
        assert!(r.contains("forbidden") && !r.contains("needle-"), "{r}");
        let r = env
            .call(
                t,
                "message.search",
                json!({"query":"needle","threadRootId":p.root}),
            )
            .await;
        assert!(!r.contains("needle-"), "{r}");
    }
    let r = env.call(t, "inbox.poll", json!({})).await;
    assert!(r.contains(CODE), "{r}");
    // 묶음 카드 — 짚은 카드 하나라도 시킨 사람이 못 보는 곳에 있으면 거절한다(새 묶음·더하기 둘 다).
    for (cards, closed) in [
        (vec![&shared.root], false),
        (vec![&shared.root, &secret.root], true),
        (vec![&dm.root], true),
    ] {
        let items: Vec<Value> = cards.iter().map(|c| json!({"mirrorOf": c})).collect();
        let mut args =
            json!({"channelId": open.ch, "threadRootId": open.root, "body": "b", "items": items});
        for more in [false, true] {
            if more {
                args["bundleId"] = json!(open.root);
            }
            let r = env.call(t, "message.askBundle", args.clone()).await;
            assert_eq!(r.contains(CODE), closed, "{r}");
        }
    }
    // 있던 묶음을 고치는 부름은 묶음 글을 답으로 준다 — 묶음이 선 곳을 시킨 사람도 봐야 한다.
    for (bundle, closed) in [(&shared, false), (&secret, true), (&dm, true)] {
        for (tool, args) in [
            (
                "message.askBundle",
                json!({"channelId": open.ch, "threadRootId": open.root, "body": "b",
                    "bundleId": bundle.root, "items": [{"mirrorOf": shared.root}]}),
            ),
            (
                "message.askBundleResolve",
                json!({"bundleId": bundle.root, "rootId": shared.root, "replyMessageId": open.root}),
            ),
        ] {
            let r = env.call(t, tool, args).await;
            assert_eq!(r.contains(CODE), closed, "{tool}: {r}");
        }
    }
    // 접힌 예약 — 걸린 곳이나 보고처를 시킨 사람이 못 보면 id 와 시각만 남는다.
    let wake = |p: &Place, to: Option<&Place>| {
        let mut w = json!({"id": "w", "reason": "why", "wakeAt": "2030-01-02T03:04:05.678Z",
            "messageId": p.root, "threadRootId": p.root});
        if let Some(to) = to {
            w["reportTo"] = json!({"channelId": to.ch, "threadRootId": to.root});
        }
        w.to_string()
    };
    let bare = r#"{"id":"w","wakeAt":"2030-01-02T03:04:05.678Z"}"#;
    let all = vec![
        wake(&shared, None),
        wake(&shared, Some(&open)),
        wake(&secret, Some(&open)),
        wake(&open, Some(&dm)),
    ];
    let hide = async |cause: &str| hide_wakes(&env.pool, &a, Some(cause), all.clone()).await;
    assert_eq!(hide(&mine).await, all);
    assert_eq!(hide(&blank).await, all);
    assert_eq!(
        hide(&theirs).await,
        [all[0].as_str(), all[1].as_str(), bare, bare]
    );
    assert_eq!(hide(&blank_theirs).await, [bare; 4]);
    let r = env
        .call(t, "attachment.fetch", json!({"attachmentId": loose}))
        .await;
    assert!(r.contains(CODE), "{r}");
    for (i, (tool, args)) in sweeps.iter().enumerate() {
        let r = env.call(t, tool, args.clone()).await;
        assert!(!r.contains("\\\"error\\\""), "{tool}: {r}");
        for gone in ["secret", "needle-dm", "note-dm", &secret.ch, &dm.ch] {
            // 계획판의 연결 id 는 이 스레드 문서의 글자다 — 진행률만 빠진다.
            assert!(!r.contains(gone), "{tool} {gone}: {r}");
        }
        if i < 4 {
            assert!(r.contains("open") && r.contains("shared"), "{tool}: {r}");
        }
    }
    let plan = env
        .call(t, "thread.plan", json!({"threadRootId": open.root}))
        .await;
    assert_ne!(plan, before[4], "못 보는 연결 그룹의 진행률이 빠진다");
    assert!(plan.contains(&shared.ch), "{plan}");

    env.switch("off").await;
    for ((tool, args), want) in sweeps.iter().zip(&before) {
        assert_eq!(&env.call(t, tool, args.clone()).await, want, "{tool}");
    }
    assert_eq!(hide(&theirs).await, all, "꺼짐");

    env.switch("on").await;
    // 임대가 없어도 원인 글에서 시킨 사람을 알면 그 사람을 따른다.
    for (who, open_all) in [(&alice, true), (&bob, false)] {
        let m = env.post(&open.ch, who, "x").await;
        env.wake(&m).await;
        let r = env
            .call(Some(&m), "message.read", json!({"channelId": secret.ch}))
            .await;
        assert_eq!(!r.contains(CODE), open_all, "{r}");
        assert!(!r.contains(UNKNOWN_CODE), "{r}");
    }
    // 러너가 스스로 하는 요청은 그대로 두고 따로 센다.
    let r = before_tool(&env.pool, &a, None, true, "inbox.poll", &json!({})).await;
    assert_eq!(r, Ok(vec![]));
    let mut m = String::new();
    render(&mut m);
    assert!(m.contains("read_runner_total 1\n"), "{m}");
}

#[tokio::test]
async fn no_preview_token_while_working_for_others() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let (env, alice, bob) = setup(&url).await;
    let open = env.place("open", "standard", "public", &[], &alice).await;
    let person = Account {
        id: alice.clone(),
        kind: "human".into(),
        ..env.me()
    };
    let refused = async |who: &Account| refuse_preview(&env.pool, who).await.unwrap();
    let live = env.post(&open.ch, &bob, "x").await;
    env.turn(&live, &open.ch, &bob, true).await;
    assert!(!refused(&env.me()).await, "꺼짐");
    env.switch("on").await;
    assert!(refused(&env.me()).await);
    assert!(!refused(&person).await, "사람은 그대로");
    exec(
        &env.pool,
        "update secret_turn_lease set ended_at = now()",
        &[],
    )
    .await;
    assert!(!refused(&env.me()).await, "끝난 일은 세지 않는다");
    // 소유자의 일과, 소유자 쪽만 쓴 스레드의 모르는 일은 내준다.
    for (by, who) in [(&bob, alice.as_str()), (&alice, "")] {
        let m = env.post(&open.ch, by, "x").await;
        env.turn(&m, &open.ch, who, true).await;
    }
    assert!(!refused(&env.me()).await, "소유자의 일 · 모름");
    // 남이 부른 스레드의 모르는 일은 내주지 않는다. 끝나면 다시 내준다.
    let m = env.post(&open.ch, &bob, "x").await;
    env.turn(&m, &open.ch, "", true).await;
    assert!(refused(&env.me()).await, "남의 스레드 · 모름");
    exec(
        &env.pool,
        "update secret_turn_lease set ended_at = now() where cause_message_id = $1::uuid",
        &[&m],
    )
    .await;
    assert!(!refused(&env.me()).await);
}
