//! 시킨 사람별 턴 맥락(`HARKROOM_TURN_PRINCIPAL`)을 실제 스키마에서 본다: 소유자(alice)와 다른 사람(bob)이 한 스레드에서 같은
//! 에이전트에게 일을 시킨 자리의 층별 읽기·쓰기 · 시킨 사람을 모르는 턴 · 원인 글을 안 싣는 옛 러너 · 옛 메모 · 꺼짐 = 예전 그대로.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::body::Body;
use axum::extract::{ConnectInfo, State};
use harkroom_server::auth::{Account, Auth};
use harkroom_server::core::mcp::route::{McpState, handle};
use harkroom_server::core::mcp::{note, thread_fact};
use harkroom_server::core::switches;
use harkroom_server::core::turn_principal::{CODE, Side, own_words, side};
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

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &[handle],
    )
    .await
}

#[derive(Clone)]
struct Env {
    pool: PgPool,
    state: McpState,
    op: String,
    agent: String,
    ch: String,
    root: String,
}

impl Env {
    fn me(&self) -> Account {
        Account {
            id: self.agent.clone(),
            handle: "tp_agent".into(),
            display_name: "a".into(),
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }

    /// 같은 스레드에서 일하는 다른 에이전트(`owner` 의 것)로 바꾼 환경.
    async fn with_agent(&self, handle: &str, owner: &str) -> Env {
        let agent = one(
            &self.pool,
            "insert into account(handle, display_name, kind) values ($1, 'a', 'agent') returning id::text",
            &[handle],
        )
        .await;
        exec(
            &self.pool,
            "insert into agent_config(account_id, instructions, owner_account_id, harness) values ($1::uuid, '', $2::uuid, 'claude-code')",
            &[&agent, owner],
        )
        .await;
        Env {
            agent,
            ..self.clone()
        }
    }

    /// 살아 있는 장부 줄 id 들.
    async fn live(&self, cause: &str) -> Vec<String> {
        let v = self
            .call(
                Some(cause),
                "thread.decision",
                json!({"threadRootId": self.root}),
            )
            .await;
        v["decisions"]
            .as_array()
            .unwrap_or_else(|| panic!("{v}"))
            .iter()
            .map(|d| d["id"].as_str().unwrap().to_owned())
            .collect()
    }

    /// 계획판 단계 하나를 고친다.
    async fn item(&self, cause: &str, id: &str, fields: Value) -> Value {
        let v = self
            .call(
                Some(cause),
                "thread.plan",
                json!({"threadRootId": self.root}),
            )
            .await;
        let mut args = json!({"threadRootId": self.root, "id": id, "ifRev": v["plan"]["rev"]});
        for (k, f) in fields.as_object().unwrap() {
            args[k] = f.clone();
        }
        self.call(Some(cause), "thread.plan.item", args).await
    }

    /// 단계에 매인 장부 줄을 올리고 id 를 준다.
    async fn line(&self, cause: &str, extra: Value) -> String {
        let mut add = json!({"kind": "decision", "sourceMessageId": cause, "label": "l"});
        for (k, f) in extra.as_object().unwrap() {
            add[k] = f.clone();
        }
        let r = self
            .call(
                Some(cause),
                "thread.decision",
                json!({"threadRootId": self.root, "add": add}),
            )
            .await;
        r["id"].as_str().unwrap_or_else(|| panic!("{r}")).to_owned()
    }

    /// 사람 글 하나 — 스레드 안.
    async fn say(&self, author: &str, body: &str) -> String {
        one(
            &self.pool,
            "insert into message(channel_id, thread_root_id, author_id, body, kind) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, 'user') returning id::text",
            &[&self.ch, &self.root, author, body],
        )
        .await
    }

    /// `principal` 이 시킨 일에서 에이전트가 쓴 글.
    async fn agent_post(&self, principal: &str, body: &str) -> String {
        one(
            &self.pool,
            "insert into message(channel_id, thread_root_id, author_id, body, kind, principal_account_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, 'user', nullif($5, '')::uuid) returning id::text",
            &[&self.ch, &self.root, &self.agent, body, principal],
        )
        .await
    }

    /// 원인 글과 그것으로 난 임대 — `principal` 이 비면 시킨 사람을 모른다.
    async fn turn(&self, cause: &str, principal: &str) {
        exec(
            &self.pool,
            "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                            expires_at, principal_account_id) \
             values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '5 minutes', \
                     nullif($6, '')::uuid)",
            &[&self.agent, &self.op, cause, &self.ch, &self.root, principal],
        )
        .await;
    }

    /// 도구 하나를 부른 답의 안쪽 JSON.
    async fn call(&self, cause: Option<&str>, tool: &str, args: Value) -> Value {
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
        let text = String::from_utf8_lossy(&b).into_owned();
        let json_text = text
            .lines()
            .find_map(|l| l.strip_prefix("data: "))
            .unwrap_or(&text);
        let v: Value = serde_json::from_str(json_text).unwrap_or_else(|e| panic!("{e}: {text}"));
        let inner = v["result"]["content"][0]["text"]
            .as_str()
            .unwrap_or_else(|| panic!("{tool}: {text}"));
        serde_json::from_str(inner).unwrap_or_else(|_| json!({ "raw": inner }))
    }

    async fn note(&self, cause: Option<&str>) -> Value {
        self.call(cause, "thread.note", json!({"threadRootId": self.root}))
            .await["note"]
            .clone()
    }

    async fn write_note(&self, cause: Option<&str>, body: &str, at: Value) -> Value {
        self.call(
            cause,
            "thread.note",
            json!({"threadRootId": self.root, "body": body, "ifUpdatedAt": at}),
        )
        .await
    }

    async fn doc(&self, cause: Option<&str>) -> String {
        let v = self
            .call(cause, "turn.context", json!({"threadRootId": self.root}))
            .await;
        v["doc"]
            .as_str()
            .unwrap_or_else(|| panic!("{v}"))
            .to_owned()
    }

    async fn decide(&self, cause: Option<&str>, source: &str, supersedes: &[&str]) -> Value {
        self.call(
            cause,
            "thread.decision",
            json!({"threadRootId": self.root, "add": {"kind": "decision", "sourceMessageId": source,
                "label": format!("label-{}", &source[..8]), "supersedes": supersedes}}),
        )
        .await
    }

    async fn switch(&self, value: &str) {
        exec(
            &self.pool,
            "insert into switch_value (key, scope, value) values ('HARKROOM_TURN_PRINCIPAL', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
            &[value],
        )
        .await;
        switches::reload(&self.pool).await.unwrap();
    }

    async fn owner_note_row(&self) -> String {
        one(
            &self.pool,
            "select body from thread_note where account_id = $1::uuid and thread_root_id = $2::uuid",
            &[&self.agent, &self.root],
        )
        .await
    }
}

/// `name` 층 글을 (본문, 참고 구획)으로 나눈다.
fn layer(doc: &str, name: &str) -> (String, String) {
    let cut = |tag: &str| {
        let (open, close) = (format!("<{tag}>"), format!("</{tag}>"));
        match (doc.find(&open), doc.find(&close)) {
            (Some(a), Some(b)) if a < b => doc[a..b].to_owned(),
            _ => String::new(),
        }
    };
    (cut(name), cut(&format!("{name}-reference")))
}

/// (환경, 소유자 alice, 다른 사람 bob) — alice 가 연 스레드.
async fn setup(url: &str) -> (Env, String, String) {
    let pool = PgPool::connect(url).await.unwrap();
    note::enable_turn_note();
    let alice = human(&pool, "tp_alice").await;
    let bob = human(&pool, "tp_bob").await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('tp_agent', 'a', 'agent') returning id::text",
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
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'tp-op', md5(random()::text)) returning id::text",
        &[&alice],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ('tp', 'standard', 'public', $1::uuid) returning id::text",
        &[&alice],
    )
    .await;
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'alice-root', 'user') returning id::text",
        &[&ch, &alice],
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
    (
        Env {
            pool,
            state,
            op,
            agent,
            ch,
            root,
        },
        alice,
        bob,
    )
}

#[tokio::test]
async fn layers_are_kept_apart_by_who_asked() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let (e, alice, bob) = setup(&url).await;
    let a_cause = e.say(&alice, "alice-says-one").await;
    let b_cause = e.say(&bob, "bob-says-one").await;
    let u_cause = e.say(&alice, "third-call").await;
    e.turn(&a_cause, &alice).await;
    e.turn(&b_cause, &bob).await;
    e.turn(&u_cause, "").await;
    let (a, b, u) = (
        Some(a_cause.as_str()),
        Some(b_cause.as_str()),
        Some(u_cause.as_str()),
    );

    // ── 꺼짐: 원인 글이 무엇이든 한 메모이고 문서도 같다.
    let w = e.write_note(b, "old-note", Value::Null).await;
    assert_eq!(w["ok"], true, "{w}");
    assert_eq!(e.note(a).await["body"], "old-note");
    assert_eq!(e.note(None).await["body"], "old-note");
    let plain = e.doc(a).await;
    assert_eq!(plain, e.doc(b).await);
    assert_eq!(plain, e.doc(None).await);
    assert!(!plain.contains("-reference>"), "{plain}");
    assert_eq!(side(&e.pool, &e.agent, b).await.unwrap(), Side::Off);

    e.switch("on").await;
    assert_eq!(
        side(&e.pool, &e.agent, a).await.unwrap(),
        Side::Owner(alice.clone())
    );
    assert_eq!(
        side(&e.pool, &e.agent, b).await.unwrap(),
        Side::Others(vec![bob.clone()])
    );
    for c in [u, None] {
        assert_eq!(
            side(&e.pool, &e.agent, c).await.unwrap(),
            Side::Unknown(Some(alice.clone()))
        );
    }

    // ── 메모. 남이 부른 적 있는 스레드의 표지 없는 옛 메모: 소유자에게는 참고, bob 에게는 없다.
    let old = e.note(a).await;
    assert_eq!(
        (&old["body"], &old["reference"]),
        (&json!("old-note"), &json!(true))
    );
    assert!(e.note(b).await.is_null());
    let w = e
        .write_note(a, "alice-note", old["updatedAt"].clone())
        .await;
    assert_eq!(w["ok"], true, "{w}");
    assert!(e.note(a).await.get("reference").is_none());
    // bob 의 턴은 제 메모를 새로 쓰고, 충돌 답에도 소유자 메모가 실리지 않는다.
    let c = e.write_note(b, "x", w["updatedAt"].clone()).await;
    assert_eq!(c["error"]["code"], "conflict", "{c}");
    assert!(!c.to_string().contains("alice-note"), "{c}");
    assert_eq!(e.write_note(b, "bob-note", Value::Null).await["ok"], true);
    assert_eq!(e.note(b).await["body"], "bob-note");
    assert_eq!(e.note(a).await["body"], "alice-note");
    // 모르는 턴은 예전처럼 읽고, 쓰면 따로 선다.
    for c in [u, None] {
        let seen = e.note(c).await;
        if c.is_some() {
            assert_eq!(seen["body"], "alice-note");
            let w = e
                .write_note(c, "unknown-note", seen["updatedAt"].clone())
                .await;
            assert_eq!(w["ok"], true, "{w}");
        }
        assert_eq!(e.note(c).await["body"], "unknown-note");
    }
    assert_eq!(e.owner_note_row().await, "alice-note");
    let list = e.call(b, "thread.note.list", json!({})).await.to_string();
    assert!(
        list.contains("bob-note") && !list.contains("alice-note"),
        "{list}"
    );
    let list = e.call(a, "thread.note.list", json!({})).await.to_string();
    assert!(
        list.contains("alice-note") && !list.contains("bob-note"),
        "{list}"
    );

    // ── 결정 장부.
    let d_a = e.decide(a, &a_cause, &[]).await;
    let d_a = d_a["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{d_a}"))
        .to_owned();
    let r = e.decide(b, &a_cause, &[]).await;
    assert_eq!(r["error"]["code"], CODE, "{r}");
    let r = e.decide(b, &b_cause, &[&d_a]).await;
    assert_eq!(r["error"]["code"], CODE, "{r}");
    let d_b = e.decide(b, &b_cause, &[]).await;
    assert_eq!(d_b["ok"], true, "{d_b}");
    let r = e.decide(u, &u_cause, &[&d_a]).await;
    assert_eq!(r["error"]["code"], CODE, "{r}");
    let r = e.decide(u, &u_cause, &[]).await;
    assert_eq!(r["ok"], true, "{r}");
    let v = e
        .call(b, "thread.decision", json!({"threadRootId": e.root}))
        .await;
    let marks: Vec<bool> = v["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["reference"] == true)
        .collect();
    assert_eq!(marks, [true, false, true], "{v}");

    // ── 요지판: 줄의 주체는 출처 보고 글의 시킨 사람이다.
    let (src_a, src_b) = (
        e.agent_post(&alice, "alice-report").await,
        e.agent_post(&bob, "bob-report").await,
    );
    let fact = |text: &str, old: &[String]| thread_fact::Fact {
        kind: "state".into(),
        text: text.into(),
        condition: None,
        supersedes: old.to_vec(),
    };
    let me = e.me();
    let (sa, sb) = (Side::Owner(alice.clone()), Side::Others(vec![bob.clone()]));
    let write = |src: String, f: thread_fact::Fact, s: Side| {
        let (pool, root, me) = (e.pool.clone(), e.root.clone(), me.clone());
        async move {
            thread_fact::write(&pool, &me, &root, &src, &f, &s)
                .await
                .unwrap()
        }
    };
    let f_a = write(src_a.clone(), fact("alice-fact", &[]), sa.clone())
        .await
        .unwrap();
    let f_b = write(src_b.clone(), fact("bob-fact", &[]), sb.clone())
        .await
        .unwrap();
    for s in [sb.clone(), Side::Unknown(Some(alice.clone()))] {
        let r = write(
            src_b.clone(),
            fact("over", std::slice::from_ref(&f_a.id)),
            s,
        )
        .await;
        assert_eq!(r.err(), Some(CODE));
    }
    let _ = f_b;

    // ── 인계 칸.
    let plan = json!({"goal": "g", "groups": [], "steps": [
        {"id": "s1", "title": "one", "state": "pending", "links": [], "dependsOn": []},
        {"id": "s2", "title": "two", "state": "pending", "links": [], "dependsOn": []}]});
    let set =
        |plan: Value, at: Value| json!({"threadRootId": e.root, "plan": plan, "ifUpdatedAt": at});
    let r = e
        .call(a, "thread.plan", set(plan.clone(), Value::Null))
        .await;
    assert!(r.get("error").is_none(), "{r}");
    let rev = || async {
        let v = e
            .call(a, "thread.plan", json!({"threadRootId": e.root}))
            .await;
        (v["plan"]["rev"].clone(), v["plan"]["updatedAt"].clone())
    };
    let hand = |step: &str, text: Value, rev: Value| json!({"threadRootId": e.root, "id": step, "handoff": text, "ifRev": rev});
    let r = e
        .call(
            a,
            "thread.plan.item",
            hand("s1", json!("alice-handoff"), rev().await.0),
        )
        .await;
    assert!(r.get("error").is_none(), "{r}");
    for (c, text) in [(b, json!("over")), (b, Value::Null), (u, json!("over"))] {
        let r = e
            .call(c, "thread.plan.item", hand("s1", text, rev().await.0))
            .await;
        assert_eq!(r["error"]["code"], CODE, "{r}");
    }
    // 통째 지우기·단계 빼기로도 못 없앤다.
    let r = e
        .call(b, "thread.plan", set(Value::Null, rev().await.1))
        .await;
    assert_eq!(r["error"]["code"], CODE, "{r}");
    let mut less = plan.clone();
    less["steps"].as_array_mut().unwrap().remove(0);
    let r = e.call(b, "thread.plan", set(less, rev().await.1)).await;
    assert_eq!(r["error"]["code"], CODE, "{r}");
    let r = e
        .call(
            b,
            "thread.plan.item",
            hand("s2", json!("bob-handoff"), rev().await.0),
        )
        .await;
    assert!(r.get("error").is_none(), "{r}");

    // ── 문서: 같은 사람 것은 본문, 나머지는 참고.
    for (cause, mine, other) in [(a, "alice", "bob"), (b, "bob", "alice")] {
        let doc = e.doc(cause).await;
        for (name, m, o) in [
            (
                "human-words",
                format!("{mine}-says-one"),
                format!("{other}-says-one"),
            ),
            (
                "thread-decisions",
                format!("{mine}-says-one"),
                format!("{other}-says-one"),
            ),
            (
                "thread-facts",
                format!("{mine}-fact"),
                format!("{other}-fact"),
            ),
        ] {
            let (own, rest) = layer(&doc, name);
            assert!(
                own.contains(&m) && !own.contains(&o),
                "{name} {mine}: {doc}"
            );
            assert!(
                rest.contains(&o) && !rest.contains(&m),
                "{name} {mine}: {doc}"
            );
        }
        assert!(doc.contains(&format!("{mine}-note")), "{doc}");
        assert!(
            !doc.contains(&format!("{other}-note")) && !doc.contains("unknown-note"),
            "{doc}"
        );
        let who = if other == "bob" { &bob } else { &alice };
        assert!(doc.contains(&format!("참고 — 시킨 사람 {who}")), "{doc}");
    }
    // 모르는 턴의 읽기는 가르지 않는다.
    let doc = e.doc(None).await;
    assert!(!doc.contains("-reference>"), "{doc}");
    assert!(
        layer(&doc, "human-words").0.contains("alice-says-one"),
        "{doc}"
    );

    // ── 소유자의 턴도 남의 인계는 고치지 못하고, 제 것은 고친다.
    let r = e
        .call(
            a,
            "thread.plan.item",
            hand("s2", json!("alice-over"), rev().await.0),
        )
        .await;
    assert_eq!(r["error"]["code"], CODE, "{r}");
    let r = e
        .call(
            a,
            "thread.plan.item",
            hand("s1", json!("alice-again"), rev().await.0),
        )
        .await;
    assert!(r.get("error").is_none(), "{r}");

    // ── 임대가 아직 없는 턴은 원인 글에서 정한다 — 소유자로 읽히지 않는다.
    let early = e.say(&bob, "bob-early").await;
    let s = side(&e.pool, &e.agent, Some(&early)).await.unwrap();
    assert!(!matches!(s, Side::Owner(_) | Side::Off), "{s:?}");

    // ── 다시 끄면 예전 표·예전 글자다.
    e.switch("off").await;
    assert_eq!(e.note(b).await["body"], "alice-note");
    let doc = e.doc(b).await;
    assert_eq!(doc, e.doc(a).await);
    assert!(
        !doc.contains("-reference>") && !doc.contains("시킨 사람"),
        "{doc}"
    );
}

#[tokio::test]
async fn an_old_note_stays_the_owners_when_nobody_else_called() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let (e, alice, bob) = setup(&url).await;
    let cause = e.say(&alice, "go").await;
    e.turn(&cause, &alice).await;
    e.write_note(Some(&cause), "old-note", Value::Null).await;
    e.switch("on").await;
    let n = e.note(Some(&cause)).await;
    assert_eq!(n["body"], "old-note");
    assert!(n.get("reference").is_none(), "{n}");
    // 표지 없는 옛 인계: 소유자만 부른 스레드에서는 시킨 사람을 모르는 턴도 고친다.
    e.switch("off").await;
    let steps = json!([{"id": "s1", "title": "one", "state": "pending", "links": [], "dependsOn": [], "handoff": "old"},
        {"id": "s2", "title": "two", "state": "pending", "links": [], "dependsOn": [], "handoff": "old"}]);
    let r = e
        .call(
            Some(&cause),
            "thread.plan",
            json!({"threadRootId": e.root, "plan": {"goal": "g", "groups": [], "steps": steps}, "ifUpdatedAt": null}),
        )
        .await;
    assert!(r.get("error").is_none(), "{r}");
    e.switch("on").await;
    let edit = |step: &'static str| {
        let e = &e;
        async move {
            let v = e
                .call(None, "thread.plan", json!({"threadRootId": e.root}))
                .await;
            let rev = v["plan"]["rev"].clone();
            e.call(
                None,
                "thread.plan.item",
                json!({"threadRootId": e.root, "id": step, "handoff": "over", "ifRev": rev}),
            )
            .await
        }
    };
    let r = edit("s1").await;
    assert!(r.get("error").is_none(), "{r}");
    // bob 이 부른 뒤에는 그 표지 없는 메모가 참고가 되고, 표지 없는 인계는 모르는 턴에게 닫힌다.
    let b = e.say(&bob, "hi").await;
    e.turn(&b, &bob).await;
    assert_eq!(e.note(Some(&cause)).await["reference"], true);
    let r = edit("s2").await;
    assert_eq!(r["error"]["code"], CODE, "{r}");
}

/// 다른 사람의 일에서 나온 보고·단계 끝내기로는 소유자의 장부 줄이 빠지지 않는다. 처분 셈도 모르는 턴의 줄을 세지 않는다.
#[tokio::test]
async fn someone_elses_work_does_not_retire_the_owners_lines() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let (e, alice, bob) = setup(&url).await;
    let a_cause = e.say(&alice, "alice-go").await;
    let b_cause = e.say(&bob, "bob-go").await;
    let u_cause = e.say(&alice, "unknown-go").await;
    e.turn(&a_cause, &alice).await;
    e.turn(&b_cause, &bob).await;
    e.turn(&u_cause, "").await;
    let (a, b, u) = (
        Some(a_cause.as_str()),
        Some(b_cause.as_str()),
        Some(u_cause.as_str()),
    );
    e.switch("on").await;
    let step =
        |id: &str| json!({"id": id, "title": id, "state": "pending", "links": [], "dependsOn": []});
    let steps = ["s1", "s2", "s3", "s4"].map(step);
    let r = e
        .call(
            a,
            "thread.plan",
            json!({"threadRootId": e.root, "plan": {"goal": "g", "groups": [], "steps": steps}, "ifUpdatedAt": null}),
        )
        .await;
    assert!(r.get("error").is_none(), "{r}");

    let add = |cause: Option<&'static str>, source: String, extra: Value| {
        let (e, by) = (&e, cause.map_or(a, |_| u));
        async move {
            let mut line = json!({"kind": "decision", "sourceMessageId": source, "label": "l"});
            for (k, v) in extra.as_object().unwrap() {
                line[k] = v.clone();
            }
            let r = e
                .call(
                    by,
                    "thread.decision",
                    json!({"threadRootId": e.root, "add": line}),
                )
                .await;
            r["id"].as_str().unwrap_or_else(|| panic!("{r}")).to_owned()
        }
    };
    let live = |cause: Option<String>| {
        let e = &e;
        async move {
            let v = e
                .call(
                    cause.as_deref(),
                    "thread.decision",
                    json!({"threadRootId": e.root}),
                )
                .await;
            v["decisions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| d["id"].as_str().unwrap().to_owned())
                .collect::<Vec<_>>()
        }
    };
    let me = || a.map(str::to_owned);
    let mut lines = Vec::new();
    for s in ["s1", "s2", "s3", "s4"] {
        let m = e.say(&alice, s).await;
        lines.push(add(None, m, json!({"stepId": s})).await);
    }
    let m = e.say(&alice, "until-answered").await;
    let answered = add(None, m, json!({"until": "answered"})).await;

    // ── 단계: bob 이 끝낸 s1·지운 s3, 모르는 턴이 끝낸 s4 의 줄은 남고, 소유자가 끝낸 s2 의 줄은 빠진다.
    for (c, args) in [
        (b, json!({"id": "s1", "state": "done"})),
        (a, json!({"id": "s2", "state": "done"})),
        (b, json!({"id": "s3", "remove": true})),
        (u, json!({"id": "s4", "state": "done"})),
    ] {
        let mut args = args;
        args["threadRootId"] = json!(e.root);
        let r = e.call(c, "thread.plan.item", args).await;
        assert!(r.get("error").is_none(), "{r}");
    }
    let now = live(me()).await;
    let kept: Vec<bool> = lines.iter().map(|l| now.contains(l)).collect();
    assert_eq!(kept, [true, false, true, true]);
    // 소유자가 다시 열고 끝내면 빠진다.
    for state in ["active", "done"] {
        let r = e
            .call(
                a,
                "thread.plan.item",
                json!({"threadRootId": e.root, "id": "s1", "state": state}),
            )
            .await;
        assert!(r.get("error").is_none(), "{r}");
    }
    assert!(!live(me()).await.contains(&lines[0]));

    // ── 답이 서면 닫히는 줄: 말한 이가 시킨 일의 보고만 센다.
    let report = |principal: String| {
        let e = &e;
        async move {
            let id = e.agent_post(&principal, "report").await;
            exec(
                &e.pool,
                "update message set meta = '{\"kind\":\"report\"}'::jsonb where id = $1::uuid",
                &[&id],
            )
            .await;
        }
    };
    report(bob.clone()).await;
    report(String::new()).await;
    assert!(live(me()).await.contains(&answered));
    e.switch("off").await;
    assert!(!live(me()).await.contains(&answered));
    assert!(!live(me()).await.contains(&lines[2]));
    e.switch("on").await;
    report(alice.clone()).await;
    assert!(!live(me()).await.contains(&answered));

    // ── 처분: 모르는 턴이 올린 줄은 소유자 턴에서 처분으로 세지 않는다. 소유자가 올리면 처분된다.
    let said = e.say(&alice, "please-file-this").await;
    add(Some("unknown"), said.clone(), json!({})).await;
    let left = |side: Side| {
        let (pool, root) = (e.pool.clone(), e.root.clone());
        async move {
            harkroom_server::core::mcp::disposal::undisposed_ids(&pool, &root, &side)
                .await
                .unwrap()
        }
    };
    let owner = Side::Owner(alice.clone());
    assert!(left(owner.clone()).await.contains(&said));
    assert!(!left(Side::Off).await.contains(&said));
    assert!(
        !left(Side::Unknown(Some(alice.clone())))
            .await
            .contains(&said)
    );
    add(None, said.clone(), json!({})).await;
    assert!(!left(owner).await.contains(&said));
}

/// 에이전트가 둘인 스레드. `x` 는 alice 의 것이고 alice 만 부른다. `y` 는 bob 이 부른다 — 소유자가 같은 경우와 다른 경우.
#[tokio::test]
async fn two_agents_in_one_thread_keep_each_persons_lines() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let (x, alice, bob) = setup(&url).await;
    let base = x.root.clone();
    for (handle, owner) in [("tp_same", &alice), ("tp_other", &bob)] {
        // 경우마다 새 스레드.
        let root = one(
            &x.pool,
            "insert into message(channel_id, author_id, body, kind) select channel_id, author_id, 'root', 'user' \
               from message where id = $1::uuid returning id::text",
            &[&base],
        )
        .await;
        let x = Env { root, ..x.clone() };
        let y = x.with_agent(handle, owner).await;
        let a = x.say(&alice, "alice-go").await;
        x.turn(&a, &alice).await;
        x.switch("on").await;
        let steps = ["s1", "s2", "s3"].map(
            |id| json!({"id": id, "title": id, "state": "pending", "links": [], "dependsOn": []}),
        );
        let r = x
            .call(
                Some(&a),
                "thread.plan",
                json!({"threadRootId": x.root, "plan": {"goal": "g", "groups": [], "steps": steps}, "ifUpdatedAt": null}),
            )
            .await;
        assert!(r.get("error").is_none(), "{r}");
        let stepped = x.line(&a, json!({"stepId": "s1"})).await;
        let answered = x
            .line(&a, json!({"kind": "directive", "until": "answered"}))
            .await;
        let r = x.item(&a, "s2", json!({"handoff": "alice-handoff"})).await;
        assert!(r.get("error").is_none(), "{r}");
        let report = x.agent_post("", "report").await;
        exec(
            &x.pool,
            "update message set meta = '{\"kind\":\"report\"}'::jsonb where id = $1::uuid",
            &[&report],
        )
        .await;
        // alice 만 부른 스레드에서는 예전처럼 어느 보고든 답으로 센다.
        assert_eq!(x.live(&a).await, vec![stepped.clone()], "{handle}");

        // bob 이 y 를 부르면 x 는 불린 적이 없어도 갈라 읽는다.
        let b = y.say(&bob, "bob-go").await;
        y.turn(&b, &bob).await;
        let r = y.item(&b, "s1", json!({"state": "done"})).await;
        assert!(r.get("error").is_none(), "{r}");
        assert_eq!(
            x.live(&a).await,
            [stepped.clone(), answered.clone()],
            "{handle}"
        );

        // bob 의 턴은 y 의 소유자여도 alice 의 줄과 인계를 바꾸지 못한다.
        let r = y.decide(Some(&b), &b, &[&stepped]).await;
        assert_eq!(r["error"]["code"], CODE, "{handle}: {r}");
        let r = y.item(&b, "s2", json!({"handoff": "over"})).await;
        assert_eq!(r["error"]["code"], CODE, "{handle}: {r}");
        let src = [
            x.agent_post(&alice, "alice-report").await,
            y.agent_post(&bob, "bob-report").await,
        ];
        let bob_side = side(&y.pool, &y.agent, Some(&b)).await.unwrap();
        assert_eq!(matches!(bob_side, Side::Owner(_)), *owner == bob);
        let fact = |old: Vec<String>| thread_fact::Fact {
            kind: "state".into(),
            text: "f".into(),
            condition: None,
            supersedes: old,
        };
        let own = Side::Owner(alice.clone());
        let f = thread_fact::write(&x.pool, &x.me(), &x.root, &src[0], &fact(vec![]), &own)
            .await
            .unwrap()
            .unwrap();
        let r = thread_fact::write(
            &y.pool,
            &y.me(),
            &y.root,
            &src[1],
            &fact(vec![f.id]),
            &bob_side,
        )
        .await
        .unwrap();
        assert_eq!(r.err(), Some(CODE), "{handle}");

        // alice 가 시킨 일이면 어느 에이전트의 턴이든 제 것을 바꾼다.
        let a2 = y.say(&alice, "alice-again").await;
        y.turn(&a2, &alice).await;
        let r = y.item(&a2, "s2", json!({"handoff": "alice-two"})).await;
        assert!(r.get("error").is_none(), "{handle}: {r}");
        let r = y.decide(Some(&a2), &a2, &[&answered]).await;
        assert_eq!(r["ok"], true, "{handle}: {r}");
        for state in ["active", "done"] {
            let r = y.item(&a2, "s1", json!({"state": state})).await;
            assert!(r.get("error").is_none(), "{r}");
        }
        assert!(!x.live(&a).await.contains(&stepped), "{handle}");

        // bob 의 줄: alice 가 단계를 끝내면 x(alice 의 것)에게는 빠지고, y 는 제 소유자의 일일 때만 뺀다.
        let line = y.line(&b, json!({"stepId": "s3"})).await;
        let r = x.item(&a, "s3", json!({"state": "done"})).await;
        assert!(r.get("error").is_none(), "{r}");
        assert!(!x.live(&a).await.contains(&line), "{handle}");
        assert_eq!(y.live(&b).await.contains(&line), *owner == bob, "{handle}");
    }
}

/// 시킨 사람을 모르는 턴은 제 표지가 달린 장부 줄만 고친다 — 에이전트의 소유자가 같은 경우와 다른 경우. 요지판 줄·처분도 같다.
#[tokio::test]
async fn unknown_turns_change_only_unknown_lines() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let (x, alice, bob) = setup(&url).await;
    let base = x.root.clone();
    let mut changed: Vec<String> = Vec::new();
    for (handle, owner) in [("tp_same", &alice), ("tp_other", &bob)] {
        // 경우마다 새 스레드.
        let root = one(
            &x.pool,
            "insert into message(channel_id, author_id, body, kind) select channel_id, author_id, 'root', 'user' \
               from message where id = $1::uuid returning id::text",
            &[&base],
        )
        .await;
        let x = Env { root, ..x.clone() };
        let y = x.with_agent(handle, owner).await;
        let a = x.say(&alice, "alice-go").await;
        x.turn(&a, &alice).await;
        let b = y.say(&bob, "bob-go").await;
        y.turn(&b, &bob).await;
        x.switch("on").await;
        let lines = [
            ("alice", x.line(&a, json!({})).await),
            ("bob", y.line(&b, json!({})).await),
        ];
        let fact = |old: Vec<String>| thread_fact::Fact {
            kind: "state".into(),
            text: "f".into(),
            condition: None,
            supersedes: old,
        };
        let mut facts = Vec::new();
        for (who, id, env) in [("alice", &alice, &x), ("bob", &bob, &y)] {
            let src = env.agent_post(id, "report").await;
            let by = Side::Others(vec![id.clone()]);
            let f = thread_fact::write(&env.pool, &env.me(), &env.root, &src, &fact(vec![]), &by)
                .await
                .unwrap()
                .unwrap();
            facts.push((who, f.id));
        }

        let u = y.say(&alice, "third-call").await;
        y.turn(&u, "").await;
        let unknown = side(&y.pool, &y.agent, Some(&u)).await.unwrap();
        assert_eq!(unknown, Side::Unknown(Some(owner.clone())), "{handle}");

        // 결정 장부.
        for (who, line) in &lines {
            let r = y.decide(Some(&u), &u, &[line]).await;
            if r["error"]["code"] != CODE {
                changed.push(format!("{handle}: {who} line: {r}"));
            }
        }
        // 요지판.
        let src = y.agent_post("", "report").await;
        for (who, f) in &facts {
            let r = thread_fact::write(
                &y.pool,
                &y.me(),
                &y.root,
                &src,
                &fact(vec![f.clone()]),
                &unknown,
            )
            .await
            .unwrap();
            if r.err() != Some(CODE) {
                changed.push(format!("{handle}: {who} fact"));
            }
        }
        // 「결정 없음」 처분.
        for (who, word) in [("alice", &a), ("bob", &b)] {
            let own = own_words(&y.pool, &unknown, vec![word.clone()])
                .await
                .unwrap();
            if !own.is_empty() {
                changed.push(format!("{handle}: {who} word"));
            }
        }

        // 제 표지가 달린 줄은 고친다.
        let mine = y.line(&u, json!({})).await;
        let u2 = y.say(&alice, "fourth-call").await;
        y.turn(&u2, "").await;
        let r = y.decide(Some(&u2), &u2, &[&mine]).await;
        assert_eq!(r["ok"], true, "{handle}: {r}");
        assert!(!y.live(&u2).await.contains(&mine), "{handle}");
    }
    assert!(changed.is_empty(), "{changed:#?}");
}
