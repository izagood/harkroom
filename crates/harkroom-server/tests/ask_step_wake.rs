//! V4 — 계획 단계에 이어진 카드에 답이 달리면 그 단계의 담당도 깨운다(`core::ask_step_wake`). 실제 Postgres 로 본다:
//! 꺼짐이면 카드 쓴 이만 깨고(그대로), 켬이면 담당도 한 번 깬다. 끝난 단계·카드 쓴 이가 담당인 단계·채널을 못 보는 담당·
//! 사람 담당은 깨우지 않는다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::ask::answer_with_option;
use harkroom_server::core::ask_step_wake::{Outcome, after_answer_with};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

async fn agent(admin: &PgPool, handle: &str) -> String {
    let id = one(
        admin,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &[handle],
    )
    .await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id, trust_siblings) \
         values ($1::uuid, 'community', null, false)",
    )
    .bind(&id)
    .execute(admin)
    .await
    .unwrap();
    id
}

/// 스레드 `root` 안의 사람 앞 선택 카드 하나.
async fn card(admin: &PgPool, ch: &str, root: &str, author: &str) -> String {
    let meta = json!({ "kind": "ask", "ask": {
        "to": { "kind": "human" },
        "prompt": "which",
        "options": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }],
    }})
    .to_string();
    one(
        admin,
        "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, 'q', 'user', $4::jsonb) returning id::text",
        &[ch, author, root, &meta],
    )
    .await
}

async fn wakes(admin: &PgPool, account: &str, id: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from wake where account_id = $1::uuid and message_id = $2::uuid and state <> 'canceled'",
    )
    .bind(account)
    .bind(id)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn inbox_rows(admin: &PgPool, account: &str, id: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from inbox where account_id = $1::uuid and message_id = $2::uuid",
    )
    .bind(account)
    .bind(id)
    .fetch_one(admin)
    .await
    .unwrap()
}

fn step(id: &str, state: &str, assignee: &str, card: &str) -> Value {
    json!({ "id": id, "title": id, "state": state, "assigneeId": assignee, "dependsOn": [],
            "links": [{ "kind": "card", "messageId": card }] })
}

#[tokio::test]
async fn an_answer_wakes_the_step_assignee_only_when_on() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["sw_rs_human"],
    )
    .await;
    let other = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["sw_rs_other"],
    )
    .await;
    let author = agent(&admin, "sw_rs_author").await;
    let owner = agent(&admin, "sw_rs_owner").await;
    let outsider = agent(&admin, "sw_rs_outsider").await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["sw-rs", &human],
    )
    .await;
    for member in [&human, &other, &author, &owner] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(member)
        .execute(&admin)
        .await
        .unwrap();
    }
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'go', 'user') returning id::text",
        &[&ch, &human],
    )
    .await;
    let first = card(&admin, &ch, &root, &author).await;
    let second = card(&admin, &ch, &root, &author).await;
    let loose = card(&admin, &ch, &root, &author).await;
    let doc = json!({ "goal": "", "groups": [], "steps": [
        step("s1", "active", &owner, &first),
        step("s2", "active", &author, &second),
        step("s3", "done", &owner, &second),
        step("s4", "active", &outsider, &second),
        step("s5", "pending", &other, &second),
        step("s6", "blocked", &owner, &second),
        step("s7", "pending", &owner, &second),
        { "id": "s8", "title": "no card", "state": "active", "assigneeId": owner, "links": [], "dependsOn": [] }
    ]})
    .to_string();
    sqlx::query(
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
    )
    .bind(&root)
    .bind(&ch)
    .bind(&doc)
    .execute(&admin)
    .await
    .unwrap();
    let mut conn = admin.acquire().await.unwrap();

    // 꺼짐(기본) — 답의 보통 길: 카드 쓴 이만 깬다. 담당에게는 줄이 없다.
    assert!(
        answer_with_option(&admin, &mut conn, &first, &human, "a")
            .await
            .unwrap()
    );
    assert_eq!(wakes(&admin, &author, &first).await, 1);
    assert_eq!(inbox_rows(&admin, &owner, &first).await, 0);
    assert_eq!(wakes(&admin, &owner, &first).await, 0);
    // 꺼짐 판정은 「깨울 수 있었다」를 적을 뿐 쓰지 않는다.
    let off = after_answer_with(&mut conn, "t", &first, Some(&author), &human, None, |_| {
        (false, false)
    })
    .await;
    assert_eq!(off.len(), 1);
    assert_eq!(off[0].outcome, Outcome::Off);
    assert_eq!(off[0].step, "s1");
    assert_eq!(off[0].assignee.as_deref(), Some(owner.as_str()));
    assert_eq!(inbox_rows(&admin, &owner, &first).await, 0);

    // 켬 — 담당도 같은 글·같은 사유로 한 번 깬다.
    let on = after_answer_with(&mut conn, "t", &first, Some(&author), &human, None, |_| {
        (true, false)
    })
    .await;
    assert_eq!(on.len(), 1);
    assert_eq!(on[0].outcome, Outcome::Woken);
    // 에이전트의 부름은 깨움 행 하나다 — inbox 줄은 깨움 행으로 옮긴 뒤 지워진다(카드 쓴 이와 같다).
    assert_eq!(wakes(&admin, &owner, &first).await, 1);
    assert_eq!(inbox_rows(&admin, &owner, &first).await, 0);
    let reason = one(
        &admin,
        "select reason from wake where account_id = $1::uuid and message_id = $2::uuid and state <> 'canceled'",
        &[&owner, &first],
    )
    .await;
    assert_eq!(reason, "ask_answered");
    // 다시 불려도 두 번 깨우지 않는다.
    let again = after_answer_with(&mut conn, "t", &first, Some(&author), &human, None, |_| {
        (true, false)
    })
    .await;
    assert_eq!(again[0].outcome, Outcome::Already);
    assert_eq!(wakes(&admin, &owner, &first).await, 1);
    assert_eq!(wakes(&admin, &author, &first).await, 1);

    // 한 카드가 여러 단계에 이어졌을 때 — 쓴 이가 담당·끝난 단계·채널 밖 담당·사람 담당은 건너뛰고, 같은 담당은 한 번만.
    let many = after_answer_with(&mut conn, "t", &second, Some(&author), &human, None, |_| {
        (true, false)
    })
    .await;
    let got: Vec<(&str, Outcome)> = many.iter().map(|j| (j.step.as_str(), j.outcome)).collect();
    assert_eq!(
        got,
        vec![
            ("s2", Outcome::Same),
            ("s3", Outcome::Done),
            ("s4", Outcome::Hidden),
            ("s5", Outcome::NotAgent),
            ("s6", Outcome::Woken),
            ("s7", Outcome::Repeat),
        ]
    );
    assert_eq!(wakes(&admin, &owner, &second).await, 1);
    assert_eq!(wakes(&admin, &outsider, &second).await, 0);
    assert_eq!(inbox_rows(&admin, &other, &second).await, 0);
    assert_eq!(wakes(&admin, &author, &second).await, 0);

    // 단계에 이어지지 않은 카드 — 아무 판정도 없다.
    let none = after_answer_with(&mut conn, "t", &loose, Some(&author), &human, None, |_| {
        (true, false)
    })
    .await;
    assert!(none.is_empty());
    assert_eq!(wakes(&admin, &owner, &loose).await, 0);

    // 스위치는 담당마다 읽는다 — 시험 값이 닿는 담당만 깨우고, 같은 카드의 다른 담당은 꺼짐 그대로다.
    let third = card(&admin, &ch, &root, &author).await;
    let peer = agent(&admin, "sw_rs_peer").await;
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&ch)
        .bind(&peer)
        .execute(&admin)
        .await
        .unwrap();
    sqlx::query("update thread_plan set doc = $2::jsonb where root_id = $1::uuid")
        .bind(&root)
        .bind(
            json!({ "goal": "", "groups": [], "steps": [
                step("s1", "active", &owner, &third),
                step("s2", "active", &peer, &third),
                step("s3", "done", &owner, &third),
            ]})
            .to_string(),
        )
        .execute(&admin)
        .await
        .unwrap();
    let tried = after_answer_with(&mut conn, "t", &third, Some(&author), &human, None, |a| {
        (a == owner, a == owner)
    })
    .await;
    let got: Vec<(Outcome, bool)> = tried.iter().map(|j| (j.outcome, j.trial)).collect();
    assert_eq!(
        got,
        vec![
            (Outcome::Woken, true),
            (Outcome::Off, false),
            (Outcome::Done, true),
        ]
    );
    assert_eq!(wakes(&admin, &owner, &third).await, 1);
    assert_eq!(wakes(&admin, &peer, &third).await, 0);
}
