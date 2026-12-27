//! 일 배정에 싣는 두 칸(시킨 사람 · 「남이 부른 적 있는 스레드」)과 임대 읽기의 시킨 사람을 실제 스키마에서 본다:
//! 폴의 값 = 같은 부름으로 낸 임대의 지금 칸 · 정하지 못하면 `null` · 그림자 칸은 새지 않음 · 기록이 없는 옛 턴은 넓게 잡음 ·
//! 지금 온 부름은 세지 않음 · 두 물음을 못 읽어도 폴은 답함.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::assign_principal;
use harkroom_server::core::lease_read::{read_create_lease, read_lease};
use harkroom_server::core::mcp::inbox_poll;
use harkroom_server::core::turn_lease::{Issue, Issued, issue};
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
    ch: String,
    op: String,
    agent: String,
}

impl Env {
    /// 글 한 줄 — `root` 가 비면 새 스레드의 머리다.
    async fn post(&self, author: &str, kind: &str, meta: &str, root: &str) -> String {
        one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
             values ($1::uuid, $2::uuid, 'x', $3, $4::jsonb, nullif($5, '')::uuid) returning id::text",
            &[&self.ch, author, kind, meta, root],
        )
        .await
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

    async fn lease(&self, cause: &str) -> Issued {
        match issue(&self.pool, &self.agent, &self.op, cause, None)
            .await
            .unwrap()
        {
            Issue::Ok(i) => i,
            _ => panic!("lease not issued"),
        }
    }

    /// 턴을 끝낸다 — 임대를 닫고 깨움을 읽음으로.
    async fn finish(&self, cause: &str) {
        exec(
            &self.pool,
            "update secret_turn_lease set ended_at = now() where cause_message_id = $1::uuid",
            &[cause],
        )
        .await;
        exec(
            &self.pool,
            "update wake set state = 'done', closed_at = now() where message_id = $1::uuid",
            &[cause],
        )
        .await;
    }

    /// 폴의 답 전체.
    async fn poll(&self) -> Value {
        let me = harkroom_server::auth::Account {
            id: self.agent.clone(),
            handle: "ap_rs_agent".into(),
            display_name: "a".into(),
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "active".into(),
            status_text: None,
            avatar_attachment_id: None,
        };
        let text = inbox_poll::answer(&self.pool, &me, &json!({}))
            .await
            .expect("answered");
        let v: Value = serde_json::from_str(&text).unwrap();
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// 그 글의 (시킨 사람 칸, 남이 부른 칸). 칸이 없으면 바깥이 `None`.
    async fn fields(&self, message: &str) -> (Option<Value>, Option<Value>) {
        let v = self.poll().await;
        let e = v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["messageId"] == message)
            .unwrap_or_else(|| panic!("{message} in {v}"));
        (
            e.get(assign_principal::PRINCIPAL_FIELD).cloned(),
            e.get(assign_principal::OTHERS_FIELD).cloned(),
        )
    }
}

#[tokio::test]
async fn poll_and_lease_read_carry_who_asked() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let alice = one(&pool, HUMAN, &["ap_rs_alice"]).await;
    let bob = one(&pool, HUMAN, &["ap_rs_bob"]).await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["ap_rs_agent"],
    )
    .await;
    exec(
        &pool,
        "insert into agent_config(account_id, instructions, owner_account_id) values ($1::uuid, '', $2::uuid)",
        &[&agent, &alice],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'ap-rs-op', md5(random()::text)) returning id::text",
        &[&alice],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ('ap-rs', 'standard', 'private', $1::uuid) returning id::text",
        &[&alice],
    )
    .await;
    for m in [&alice, &bob, &agent] {
        exec(
            &pool,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&ch, m],
        )
        .await;
    }
    let env = Env {
        pool: pool.clone(),
        ch,
        op,
        agent: agent.clone(),
    };
    let yes = |v: &str| Some(json!(v));
    let now = "2020-01-01T00:00:00.000Z";

    // ① 소유자가 새 스레드에서 부름: 시킨 사람 = 소유자, 남이 부른 적 없음. bob 이 글만 쓴 것은 세지 않는다(기록이 다 있다).
    let a1 = env.post(&alice, "user", "{}", "").await;
    env.post(&bob, "user", "{}", &a1).await;
    env.wake(&a1, "mention").await;
    assert_eq!(env.fields(&a1).await, (yes(&alice), Some(json!(false))));
    // 임대의 지금 칸과 같고, 임대 읽기 둘이 그 값을 싣는다.
    let l = env.lease(&a1).await;
    let read = read_lease(&pool, &l.lease_id, &l.token, now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read.principal_account_id, Some(alice.clone()));
    let create = read_create_lease(&pool, &l.lease_id, &l.token, now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(create.principal_account_id, Some(alice.clone()));
    // 에이전트가 턴 안에서 쓴 글(임대 뒤)은 「기록 없는 옛 턴」이 아니다.
    env.post(&agent, "user", "{}", &a1).await;
    env.finish(&a1).await;
    let a2 = env.post(&alice, "user", "{}", &a1).await;
    env.wake(&a2, "mention").await;
    assert_eq!(env.fields(&a2).await, (yes(&alice), Some(json!(false))));
    env.finish(&a2).await;

    // ② bob 이 부름: 그 부름에서는 시킨 사람 칸이 말하고, 턴이 선 뒤의 부름부터 스레드 칸이 참이다.
    let b1 = env.post(&bob, "user", "{}", &a1).await;
    env.wake(&b1, "mention").await;
    assert_eq!(env.fields(&b1).await, (yes(&bob), Some(json!(false))));
    env.lease(&b1).await;
    env.finish(&b1).await;
    let a3 = env.post(&alice, "user", "{}", &a1).await;
    env.wake(&a3, "mention").await;
    assert_eq!(env.fields(&a3).await, (yes(&alice), Some(json!(true))));
    env.finish(&a3).await;

    // ③ 예약으로 깬 줄: 지금 값이 비어 있다 → `null`. 그림자 칸에 값이 있어도 싣지 않고, 임대 읽기도 비어 있다.
    let root = env.post(&alice, "user", "{}", "").await;
    let w = env
        .post(&agent, "wake", "{\"kind\":\"wake\",\"wake\":{}}", &root)
        .await;
    exec(
        &pool,
        "update message set shadow_principal_id = $2::uuid where id = $1::uuid",
        &[&w, &alice],
    )
    .await;
    env.wake(&w, "wake").await;
    // 첫 임대보다 앞선 에이전트 글이 있으니 기록 없는 스레드인데, 소유자 아닌 사람의 글이 없다 → 거짓.
    env.post(&agent, "user", "{}", &root).await;
    assert_eq!(
        env.fields(&w).await,
        (Some(Value::Null), Some(json!(false)))
    );
    let l = env.lease(&w).await;
    exec(
        &pool,
        "update secret_turn_lease set shadow_principal_id = $2::uuid where id = $1::uuid",
        &[&l.lease_id, &alice],
    )
    .await;
    let read = read_lease(&pool, &l.lease_id, &l.token, now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read.principal_account_id, None);

    // ④ 시킨 사람이 빈 임대가 있는 스레드에 bob 의 글이 하나 서면 넓게 잡아 참이다.
    let b = env.post(&bob, "user", "{}", &root).await;
    assert_eq!(env.fields(&w).await, (Some(Value::Null), Some(json!(true))));
    exec(&pool, "delete from message where id = $1::uuid", &[&b]).await;
    assert_eq!(env.fields(&w).await.1, Some(json!(false)));
    env.finish(&w).await;

    // ⑤ 임대를 적기 전의 옛 스레드: bob 이 연 스레드에 에이전트 글만 있다 → 참. 그 뒤 소유자의 임대가 서도 참으로 남는다.
    let old = env.post(&bob, "user", "{}", "").await;
    env.post(&agent, "user", "{}", &old).await;
    let a4 = env.post(&alice, "user", "{}", &old).await;
    env.wake(&a4, "mention").await;
    assert_eq!(env.fields(&a4).await, (yes(&alice), Some(json!(true))));
    env.lease(&a4).await;
    assert_eq!(env.fields(&a4).await, (yes(&alice), Some(json!(true))));

    // ⑤-2 내 카드에 소유자가 아닌 사람이 답한 스레드는 참이다. 소유자가 답한 것은 세지 않는다.
    let c = env.post(&alice, "user", "{}", "").await;
    env.wake(&c, "mention").await;
    env.lease(&c).await;
    for (who, want) in [(&alice, false), (&bob, true)] {
        let ask = format!("{{\"ask\":{{\"answeredWith\":\"a\",\"answeredBy\":\"{who}\"}}}}");
        env.post(&agent, "user", &ask, &c).await;
        assert_eq!(env.fields(&c).await, (yes(&alice), Some(json!(want))));
    }

    // ⑤-3 다른 에이전트가 세운 카드로 깬 턴 — 스위치도 그림자도 켜지 않았다. 카드에 적힌 시킨 사람은 bob, 이 에이전트의 소유자는 alice 다.
    // 둘 가운데 하나가 답했거나 답이 없으면 bob, 다른 이가 답했거나 답한 이를 모르면 빈다. 폴의 값과 임대의 값이 같다.
    let helper = one(
        &pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["ap_rs_helper"],
    )
    .await;
    let carol = one(&pool, HUMAN, &["ap_rs_carol"]).await;
    let h = env.post(&alice, "user", "{}", "").await;
    let by = |who: &str| format!("{{\"ask\":{{\"answeredWith\":\"a\",\"answeredBy\":\"{who}\"}}}}");
    let closed = |who: &str, why: &str| {
        format!(
            "{{\"ask\":{{\"closedAt\":\"2026-01-01T00:00:00Z\",\"closedBy\":\"{who}\",\"closedReason\":\"{why}\"}}}}"
        )
    };
    for (meta, want) in [
        (by(&bob), Some(&bob)),
        (by(&alice), Some(&bob)),
        (by(&carol), None),
        (closed(&carol, "replied"), None),
        (closed(&bob, "replied"), Some(&bob)),
        (closed(&carol, "declined"), Some(&bob)),
        ("{\"ask\":{\"answeredWith\":\"a\"}}".to_owned(), None),
        ("{\"ask\":{}}".to_owned(), Some(&bob)),
        ("{}".to_owned(), Some(&bob)),
    ] {
        let m = env.post(&helper, "user", &meta, &h).await;
        exec(
            &pool,
            "update message set principal_account_id = $2::uuid where id = $1::uuid",
            &[&m, &bob],
        )
        .await;
        env.wake(&m, "mention").await;
        let value = Some(want.map_or(Value::Null, |w| json!(w)));
        assert_eq!(env.fields(&m).await.0, value, "{meta}");
        let l = env.lease(&m).await;
        let read = read_lease(&pool, &l.lease_id, &l.token, now)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(read.principal_account_id.as_ref(), want, "{meta}");
        env.finish(&m).await;
    }

    // ⑥ 두 물음을 못 읽어도(표가 없어짐) 폴은 답하고, 못 읽은 칸은 싣지 않는다.
    exec(
        &pool,
        "alter table secret_turn_lease rename to secret_turn_lease_gone",
        &[],
    )
    .await;
    assert_eq!(env.fields(&a4).await, (yes(&alice), None));
}
