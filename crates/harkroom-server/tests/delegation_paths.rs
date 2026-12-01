//! F1e-1 — `agent.call` 의 `paths` 가 정규화돼 위임 행(`team_delegation.paths`)에 적히는지, 틀린 경로·알리기·자기 조각·칸을 못 쓰는
//! 서버에서는 아무것도 쓰지 않고 거절되는지, 위임 그림자가 그 경로를 하위 작업 행으로 옮겨 적는지를 실제 스키마에서 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::delegation_paths;
use harkroom_server::core::mcp::msg_post::answer_call;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::work_shadow::delegation_created_with;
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

async fn agent(pool: &PgPool, handle: &str, owner: &Account, online: bool) -> Account {
    let a = mk(pool, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&a.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    if online {
        sqlx::query(
            "insert into agent_presence(account_id, expires_at) values ($1::uuid, now() + interval '5 minutes')",
        )
        .bind(&a.id)
        .execute(pool)
        .await
        .unwrap();
    }
    a
}

/// 도구 결과(`content[0].text`)의 안쪽 JSON.
fn inner(result: &str) -> Value {
    let v: Value = serde_json::from_str(result).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

/// 이 스레드의 위임 행 — (위임 id, 닫는 조건, 경로), 세운 순서로.
async fn rows(pool: &PgPool, root: &str) -> Vec<(String, String, Vec<String>)> {
    sqlx::query_as(
        "select id::text, close_on, paths from team_delegation \
          where thread_root_id = $1::uuid order by created_at, id",
    )
    .bind(root)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn thread_messages(pool: &PgPool, root: &str) -> i64 {
    sqlx::query_scalar("select count(*) from message where thread_root_id = $1::uuid")
        .bind(root)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn paths_are_normalized_onto_the_delegation_row() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 이것 하나다.
    unsafe {
        std::env::set_var("HARKROOM_DELEGATION_V2", "on");
        std::env::set_var("HARKROOM_DELEGATION_IMPLICIT", "off");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let alice = mk(&pool, "dp-alice", "human").await;
    let me = agent(&pool, "dp-me", &alice, true).await;
    let _mate = agent(&pool, "dp-mate", &alice, true).await;
    let _other = agent(&pool, "dp-other", &alice, true).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('dp-ch', 'standard', 'public', $1::uuid) returning id::text",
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
    let call = |extra: Value| {
        let mut args = json!({ "channelId": channel, "threadRootId": root, "body": "해 줘" });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (st, who) = (&st, me.clone());
        async move {
            answer_call(st, &who, &args, None, None, false, true, false)
                .await
                .expect("answered")
        }
    };

    // 칸을 쓸 수 있는지 확인되기 전의 서버 — 경로를 준 부름만 거절한다(경로 없이 조용히 세우지 않는다). 경로 없는 부름은 그대로 선다.
    assert!(!delegation_paths::write_ready());
    let early = call(json!({ "to": ["dp-mate"], "paths": ["src/core"] })).await;
    assert!(early.contains("paths_unavailable"), "{early}");
    assert_eq!(thread_messages(&pool, &root).await, 0);
    let plain = inner(&call(json!({ "to": ["dp-mate"] })).await);
    assert!(plain["delegationId"].is_string(), "{plain}");
    assert_eq!(rows(&pool, &root).await.len(), 1);
    assert!(rows(&pool, &root).await[0].2.is_empty());

    delegation_paths::enable_write();
    delegation_paths::enable_read();
    let before = thread_messages(&pool, &root).await;

    // 틀린 경로 — 하나라도 틀리면 아무것도 쓰지 않는다.
    for bad in [
        json!(["src/*"]),
        json!(["ok", "a/../b"]),
        json!(["has space"]),
        json!(["/"]),
        json!(["a//b"]),
    ] {
        let r = call(json!({ "to": ["dp-mate"], "paths": bad })).await;
        assert!(r.contains("bad_paths"), "{bad}: {r}");
    }
    // 알리기(`expect: "none"`)와 자기 조각(`to` 가 나 하나)에는 경로를 적지 않는다.
    let none = call(json!({ "to": ["dp-mate"], "expect": "none", "paths": ["src"] })).await;
    assert!(
        none.contains("bad_request") && none.contains("paths"),
        "{none}"
    );
    let own = call(json!({ "to": ["dp-me"], "expect": "report", "paths": ["src"] })).await;
    assert!(
        own.contains("bad_request") && own.contains("paths"),
        "{own}"
    );
    assert_eq!(thread_messages(&pool, &root).await, before);
    assert_eq!(rows(&pool, &root).await.len(), 1);

    // 맞는 경로 — 앞뒤를 떼고 겹치는 것을 접어 적는다. 순서는 적은 대로.
    let ok = inner(
        &call(json!({ "to": ["dp-mate"], "paths": ["./src/core/", "docs/a.md", "src/core", "/repo/@x/pkg+1"] }))
            .await,
    );
    let first = ok["delegationId"].as_str().expect("delegation").to_owned();
    let all = rows(&pool, &root).await;
    let row = all.iter().find(|r| r.0 == first).expect("row");
    assert_eq!(row.1, "report");
    assert_eq!(row.2, vec!["src/core", "docs/a.md", "repo/@x/pkg+1"]);

    // 묻기(`expect: "reply"`)에도 적힌다 — 닫는 조건과 경로가 한 문장으로 선다.
    let ask = inner(
        &call(json!({ "to": ["dp-other"], "expect": "reply", "paths": ["src/core/x.rs"] })).await,
    );
    let second = ask["delegationId"].as_str().expect("delegation").to_owned();
    let all = rows(&pool, &root).await;
    let row = all.iter().find(|r| r.0 == second).expect("row");
    assert_eq!(row.1, "reply");
    assert_eq!(row.2, vec!["src/core/x.rs"]);
    // 두 위임의 경로는 마디 단위로 겹친다(윗 폴더 ↔ 그 아래 파일).
    let first_paths = &all.iter().find(|r| r.0 == first).unwrap().2;
    assert!(delegation_paths::any_overlap(first_paths, &row.2));

    // 빈 배열은 안 적은 것과 같다.
    let empty = inner(&call(json!({ "to": ["dp-other"], "paths": [] })).await);
    let third = empty["delegationId"]
        .as_str()
        .expect("delegation")
        .to_owned();
    let all = rows(&pool, &root).await;
    assert!(all.iter().find(|r| r.0 == third).unwrap().2.is_empty());

    // 위임 그림자 — 하위 작업 행에 같은 경로가 옮겨 적힌다. 경로 없는 위임의 작업은 빈 채다.
    let work_paths = |deleg: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, Vec<String>>(
                "select paths from work where delegation_id = $1::uuid",
            )
            .bind(deleg)
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(delegation_created_with(&pool, &first).await.unwrap(), 1);
    assert_eq!(
        work_paths(first.clone()).await,
        vec![vec![
            "src/core".to_owned(),
            "docs/a.md".into(),
            "repo/@x/pkg+1".into()
        ]]
    );
    assert_eq!(delegation_created_with(&pool, &third).await.unwrap(), 1);
    assert_eq!(work_paths(third).await, vec![Vec::<String>::new()]);
}
