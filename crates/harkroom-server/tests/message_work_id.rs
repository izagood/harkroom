//! CL-9 N5 — 글을 일에 붙이기(`message.work_id`, 240)와 위임 작업 행을 위임 글과 같은 tx 로 세우기를 실제 스키마에서 본다.
//! ① 꺼져 있으면(권한 확인 전) 위임 글·작업 로그 글 모두 `work_id` 가 빈다 ② 켜면 `agent.call` 이 돌아온 순간 하위 작업 행이
//! 이미 있고(커밋 뒤 따로 적지 않는다) 피드가 위임 글을 그 일로 읽는다(글 행은 고치지 않는다) ③ 담당의 작업 로그 글(진행)은 그 하위 작업에 붙는다
//! ④ 위임자의 진행 글은 위임자의 일(부모)에 붙는다 ⑤ 사람 글·채팅 칸 글은 비운다 ⑥ 작업 표 읽기가 깨져도 글 쓰기는 되고 칸만 빈다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::{answer_call, answer_progress};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::{message_work, work_shadow};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap();
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: kind.into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

async fn agent(pool: &PgPool, handle: &str, owner: &Account) -> Account {
    let a = mk(pool, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&a.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into agent_presence(account_id, expires_at) values ($1::uuid, now() + interval '5 minutes')",
    )
    .bind(&a.id)
    .execute(pool)
    .await
    .unwrap();
    a
}

/// 도구 결과(`content[0].text`)의 안쪽 JSON.
fn inner(result: &str) -> Value {
    let v: Value = serde_json::from_str(result).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

async fn work_of(pool: &PgPool, message: &str) -> Option<String> {
    sqlx::query_scalar("select work_id::text from message where id = $1::uuid")
        .bind(message)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// 피드가 읽는 일(`WORK_OF_SQL`).
async fn feed_work(pool: &PgPool, root: &str, message: &str) -> Option<String> {
    let rows: Vec<(String, String, Option<String>, Option<String>)> =
        sqlx::query_as(harkroom_server::core::msg_list::WORK_OF_SQL)
            .bind(root)
            .bind(vec![message.to_owned()])
            .fetch_all(pool)
            .await
            .unwrap();
    assert!(rows.len() <= 1, "{rows:?}");
    rows.into_iter().next().map(|r| r.1)
}

async fn lane_of(pool: &PgPool, message: &str) -> Option<String> {
    sqlx::query_scalar("select lane from message where id = $1::uuid")
        .bind(message)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// 위임 id → (위임 글, 담당의 하위 작업 id 들).
async fn delegation_works(pool: &PgPool, delegation: &str) -> (String, Vec<String>) {
    let msg: String =
        sqlx::query_scalar("select message_id::text from team_delegation where id = $1::uuid")
            .bind(delegation)
            .fetch_one(pool)
            .await
            .unwrap();
    let works: Vec<String> = sqlx::query_scalar(
        "select id::text from work where delegation_id = $1::uuid order by assignee_account_id",
    )
    .bind(delegation)
    .fetch_all(pool)
    .await
    .unwrap();
    (msg, works)
}

#[tokio::test]
async fn posts_are_attached_to_their_work_in_the_post_tx() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    unsafe {
        std::env::set_var("HARKROOM_DELEGATION_IMPLICIT", "off");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    // 운영 GRANT 표(`db-test-grants.sh` MESSAGE_WORK_ID_GRANTS)만 가진 역할에서 기동 확인이 켜지는가.
    if let Ok(w) = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        let w = PgPool::connect(&w).await.unwrap();
        let mut need: Vec<(&str, &str)> = message_work::WORK_ID_WRITE_PRIVILEGES.to_vec();
        need.extend_from_slice(work_shadow::WORK_SHADOW_PRIVILEGES);
        let missing = harkroom_server::write::missing_in(
            &w,
            &need,
            harkroom_server::core::work::WORK_SEQUENCE_PRIVILEGES,
        )
        .await
        .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
    }
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let alice = mk(&pool, "mw-alice", "human").await;
    let lead = agent(&pool, "mw-lead", &alice).await;
    let worker = agent(&pool, "mw-worker", &alice).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('mw-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let root: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(&channel)
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();

    let call = |body: &'static str| {
        let args = json!({ "channelId": channel, "threadRootId": root, "body": body, "to": ["mw-worker"] });
        let (st, who) = (&st, lead.clone());
        async move {
            let out = answer_call(st, &who, &args, None, None, false, true)
                .await
                .expect("answered");
            inner(&out)["delegationId"]
                .as_str()
                .unwrap_or_else(|| panic!("no delegation: {out}"))
                .to_owned()
        }
    };
    let progress = |who: &Account, body: &'static str| {
        let args = json!({ "channelId": channel, "threadRootId": root, "body": body });
        let (st, who) = (&st, who.clone());
        async move {
            let out = answer_progress(st, &who, &args, None, None, false)
                .await
                .expect("answered");
            inner(&out)["message"]["id"]
                .as_str()
                .unwrap_or_else(|| panic!("no message: {out}"))
                .to_owned()
        }
    };

    // ① 꺼짐 — 위임 글·작업 로그 글 모두 비고, 하위 작업 행은 같은 tx 에서 서지 않는다(그림자도 꺼져 있다).
    assert!(!message_work::write_ready());
    let off = call("off").await;
    let (off_msg, off_works) = delegation_works(&pool, &off).await;
    assert_eq!(work_of(&pool, &off_msg).await, None);
    assert_eq!(feed_work(&pool, &root, &off_msg).await, None);
    assert!(off_works.is_empty(), "{off_works:?}");

    work_shadow::enable(pool.clone());
    message_work::enable_write();
    assert!(message_work::write_ready());

    // ② 켬 — 돌아온 순간 하위 작업이 이미 있고(spawn 을 기다리지 않는다) 위임 글이 그 일에 붙는다.
    let on = call("on").await;
    let (on_msg, on_works) = delegation_works(&pool, &on).await;
    assert_eq!(on_works.len(), 1, "{on_works:?}");
    assert_eq!(lane_of(&pool, &on_msg).await.as_deref(), Some("work"));
    assert_eq!(
        feed_work(&pool, &root, &on_msg).await,
        Some(on_works[0].clone())
    );
    let state: String = sqlx::query_scalar("select state from work where id = $1::uuid")
        .bind(&on_works[0])
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(state, "running");
    // 하위 작업의 부모는 위임자의 일(뿌리)이다.
    let lead_work: String =
        sqlx::query_scalar("select parent_id::text from work where id = $1::uuid")
            .bind(&on_works[0])
            .fetch_one(&pool)
            .await
            .unwrap();

    // ③ 담당의 진행 글 → 그 하위 작업.
    let w_log = progress(&worker, "working").await;
    assert_eq!(lane_of(&pool, &w_log).await.as_deref(), Some("work"));
    assert_eq!(work_of(&pool, &w_log).await, Some(on_works[0].clone()));
    // ④ 위임자의 진행 글 → 위임자의 일(부모).
    let l_log = progress(&lead, "waiting").await;
    assert_eq!(work_of(&pool, &l_log).await, Some(lead_work.clone()));
    // 열린 작업이 없는 에이전트의 진행 글은 빈다.
    let stranger = agent(&pool, "mw-stranger", &alice).await;
    let s_log = progress(&stranger, "hi").await;
    assert_eq!(work_of(&pool, &s_log).await, None);

    // ⑤ 사람 글(채팅 칸)은 비운다 — 손으로 넣은 글은 이 길을 타지 않으니 사람의 진행 글로 확인할 수 없다. 대신 SQL 이
    //    작업 로그 칸·에이전트에만 묻는지는 `author_work` 의 인자로 본다.
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(
        message_work::author_work(&mut tx, false, true, Some(&root), &worker.id)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        message_work::author_work(&mut tx, true, false, Some(&root), &worker.id)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        message_work::author_work(&mut tx, true, true, Some(&root), &worker.id)
            .await
            .unwrap(),
        Some(on_works[0].clone())
    );
    // ⑥ 작업 표 읽기가 깨지면(같은 이름의 임시 표가 앞에 선다) 비우고, 세이브포인트로 되돌려 tx 는 계속 쓸 수 있다.
    sqlx::query("create temp table work (x int)")
        .execute(&mut *tx)
        .await
        .unwrap();
    let before = message_work::fallbacks();
    assert_eq!(
        message_work::author_work(&mut tx, true, true, Some(&root), &worker.id)
            .await
            .unwrap(),
        None
    );
    assert!(!message_work::delegation_in_tx(&mut tx, &on).await.unwrap());
    assert_eq!(message_work::fallbacks(), before + 2);
    let one: i32 = sqlx::query_scalar("select 1")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(one, 1);
    tx.rollback().await.unwrap();

    // 되풀이 — 이미 선 위임에 다시 불러도 새 행이 서지 않고 글의 칸도 그대로다.
    let mut tx = pool.begin().await.unwrap();
    assert!(message_work::delegation_in_tx(&mut tx, &on).await.unwrap());
    tx.commit().await.unwrap();
    let (_, again) = delegation_works(&pool, &on).await;
    assert_eq!(again, on_works);
    assert_eq!(
        feed_work(&pool, &root, &on_msg).await,
        Some(on_works[0].clone())
    );

    // 옛 판이 쓴 글(칸을 하위 작업으로 고쳐 적음)도 같은 값이다.
    sqlx::query("update message set work_id = $2::uuid where id = $1::uuid")
        .bind(&on_msg)
        .bind(&on_works[0])
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        feed_work(&pool, &root, &on_msg).await,
        Some(on_works[0].clone())
    );
    // 커밋 뒤 따로 선 하위 작업(옛 그림자 길)은 글의 칸을 바꿔 읽지 않는다 — 빈 글은 여전히 비고, 적힌 글은 적힌 값이다.
    work_shadow::delegation_created_with(&pool, &off)
        .await
        .unwrap();
    let (_, late) = delegation_works(&pool, &off).await;
    assert_eq!(late.len(), 1);
    assert_eq!(feed_work(&pool, &root, &off_msg).await, None);
    sqlx::query("update message set work_id = $2::uuid where id = $1::uuid")
        .bind(&off_msg)
        .bind(&lead_work)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        feed_work(&pool, &root, &off_msg).await,
        Some(lead_work.clone())
    );
}
