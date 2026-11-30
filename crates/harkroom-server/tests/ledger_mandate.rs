//! 원장 위임장 그림자(`core::ledger_mandate`, G1)의 읽기를 실제 스키마에서 본다 — 스레드 위임장은 그 머리에서 선 것만,
//! 턴의 작업은 임대의 원인 글로 찾고 찾은 길을 남긴다. 아무것도 쓰지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::ledger_mandate::{MergeFacts, compare, thread_mandate};
use harkroom_server::core::work::{NewWork, create};
use sqlx::PgPool;

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

const MSG: &str = "insert into message(channel_id, author_id, body, kind, meta) \
     values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text";
const MANDATE: &str = "insert into mandate(owner_account_id, root_message_id, channel_id, thread_root_id) \
     values ($1::uuid, $2::uuid, $3::uuid, $2::uuid) returning id::text";

fn facts(
    agent: &str,
    thread: Option<&str>,
    cause: Option<&str>,
    lease_mandate: Option<&str>,
) -> MergeFacts {
    MergeFacts {
        agent: agent.to_string(),
        channel: None,
        thread: thread.map(str::to_string),
        // 없는 임대 — 턴을 깨운 사람은 모름으로 읽힌다.
        lease: "00000000-0000-4000-8000-000000000001".to_string(),
        cause: cause.map(str::to_string),
        lease_mandate: lease_mandate.map(str::to_string),
        allowed: false,
        used_line: false,
        repo: "acme/widgets".to_string(),
        pr: Some(1),
        head: None,
        gh_user: None,
    }
}

#[tokio::test]
async fn thread_mandate_is_read_from_its_own_head_and_work_by_cause() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["lm_human"]).await;
    let agent = one(&admin, "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", &["lm_agent"]).await;
    let ch = one(&admin, "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text", &["lm", &human]).await;

    // 머리 A — 위임장이 그 머리에서 섰다.
    let head_a = one(&admin, MSG, &[&ch, &human]).await;
    let mandate_a = one(&admin, MANDATE, &[&human, &head_a, &ch]).await;
    sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
        .bind(&head_a)
        .bind(&mandate_a)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        thread_mandate(&admin, &head_a).await.unwrap(),
        Some(mandate_a.clone())
    );

    // 머리 B — 글에는 A 의 위임장이 적혀 있다(다른 스레드의 것). 물려주지 않는다.
    let head_b = one(&admin, MSG, &[&ch, &human]).await;
    sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
        .bind(&head_b)
        .bind(&mandate_a)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(thread_mandate(&admin, &head_b).await.unwrap(), None);

    // 머리 C — 위임장이 없다.
    let head_c = one(&admin, MSG, &[&ch, &human]).await;
    assert_eq!(thread_mandate(&admin, &head_c).await.unwrap(), None);

    // 원인 글이 낳은 작업 — `source` 로 찾는다. 임대에 위임장이 없고 스레드엔 있다(줄은 없다).
    let work = create(
        &admin,
        &NewWork {
            channel_id: &ch,
            thread_root_id: &head_a,
            source_message_id: Some(&head_a),
            assignee_account_id: Some(&agent),
            requester_account_id: Some(&human),
            cause_account_id: Some(&human),
            title: "root",
            ..Default::default()
        },
        Some(&human),
    )
    .await
    .unwrap()
    .unwrap();
    let (b, agree, seen) = compare(&admin, &facts(&agent, Some(&head_a), Some(&head_a), None))
        .await
        .unwrap();
    assert_eq!((b, agree), ("match_no_line", Some(true)));
    assert_eq!(seen.via, "source");
    assert_eq!(seen.work_root, Some(true));
    assert!(seen.thread_mandate && !seen.lease_key && !seen.work_key);
    assert_eq!((seen.narrow, seen.wide), (false, false));
    assert_eq!((seen.principal.clone(), seen.principal_owner), (None, None));

    // 원인 글이 다른 글이면 스레드의 열린 작업(근삿값)으로 떨어진다.
    let other = one(&admin, MSG, &[&ch, &human]).await;
    let (_, _, seen) = compare(&admin, &facts(&agent, Some(&head_a), Some(&other), None))
        .await
        .unwrap();
    assert_eq!(seen.via, "thread");

    // 같은 위임장을 임대가 들고 있으면 `same_mandate`.
    let (b, agree, seen) = compare(
        &admin,
        &facts(&agent, Some(&head_a), Some(&head_a), Some(&mandate_a)),
    )
    .await
    .unwrap();
    assert_eq!((b, agree), ("same_mandate", Some(true)));
    assert!(seen.lease_key);

    // 원인 글·스레드가 없으면 작업을 찾지 않는다. 작업이 없는 스레드는 `none`.
    let (b, _, seen) = compare(&admin, &facts(&agent, Some(&head_a), None, None))
        .await
        .unwrap();
    assert_eq!((b, seen.via), ("no_work", "no_cause"));
    let (b, _, seen) = compare(&admin, &facts(&agent, None, Some(&head_a), None))
        .await
        .unwrap();
    assert_eq!((b, seen.via), ("no_work", "no_thread"));
    let (b, _, seen) = compare(&admin, &facts(&agent, Some(&head_c), Some(&head_c), None))
        .await
        .unwrap();
    assert_eq!((b, seen.via), ("no_work", "none"));

    // 읽기뿐이다 — 작업 행의 위임장 칸은 그대로 비어 있다.
    let key: Option<String> =
        sqlx::query_scalar("select mandate_id::text from work where id = $1::uuid")
            .bind(&work)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(key, None);
}
