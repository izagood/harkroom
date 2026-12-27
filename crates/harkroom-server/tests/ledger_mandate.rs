//! 원장 위임장 그림자(`core::ledger_mandate`, G1)의 읽기를 실제 스키마에서 본다 — 스레드 위임장은 그 머리에서 선 것만,
//! 턴의 작업은 임대의 원인 글로 찾고 찾은 길을 남긴다. 아무것도 쓰지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::ledger_mandate::{
    MergeFacts, compare, resolve_for_merge, thread_mandate,
};
use harkroom_server::core::mandate_line_match::{MergeAction, find_line};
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

/// `on` 판정의 관문(`resolve_for_merge`) — 임대에 위임장이 없고, 작업을 정밀하게 찾았고, 스레드 위임장이 그 머리의 것이고,
/// 턴을 깨운 사람이 소유자·맡긴 사람일 때만 스레드 위임장을 돌려준다. 그 밖에는 전부 지금 길로 닫는다.
#[tokio::test]
async fn on_judgement_fills_only_through_every_gate() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let owner = one(&admin, HUMAN, &["lg_owner"]).await;
    let stranger = one(&admin, HUMAN, &["lg_stranger"]).await;
    let agent = one(&admin, AGENT, &["lg_agent"]).await;
    let other_agent = one(&admin, AGENT, &["lg_other"]).await;
    for a in [&agent, &other_agent] {
        sqlx::query(
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(a)
        .bind(&owner)
        .execute(&admin)
        .await
        .unwrap();
    }
    let ch = one(&admin, "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text", &["lg", &owner]).await;
    let operator = one(&admin, "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'lg', 'lg-token-hash') returning id::text", &[&owner]).await;

    let head = one(&admin, MSG, &[&ch, &owner]).await;
    let mandate = one(&admin, MANDATE, &[&owner, &head, &ch]).await;
    sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
        .bind(&head)
        .bind(&mandate)
        .execute(&admin)
        .await
        .unwrap();
    create(
        &admin,
        &NewWork {
            channel_id: &ch,
            thread_root_id: &head,
            source_message_id: Some(&head),
            assignee_account_id: Some(&agent),
            requester_account_id: Some(&owner),
            cause_account_id: Some(&owner),
            title: "root",
            ..Default::default()
        },
        Some(&owner),
    )
    .await
    .unwrap()
    .unwrap();

    // 임대 — 산 임대는 (에이전트, 원인 글)에 하나라 깨운 사람을 바꿔 가며 본다. 다른 에이전트의 임대도 하나.
    const LEASE: &str = "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, principal_account_id) \
         values ($1, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, now() + interval '5 minutes', $6::uuid) returning id::text";
    let by_owner = one(
        &admin,
        LEASE,
        &["lg-l1", &agent, &operator, &head, &ch, &owner],
    )
    .await;
    let foreign = one(
        &admin,
        LEASE,
        &["lg-l2", &other_agent, &operator, &head, &ch, &owner],
    )
    .await;
    let woke_by = |who: Option<String>| {
        let (admin, lease) = (admin.clone(), by_owner.clone());
        async move {
            sqlx::query(
                "update secret_turn_lease set principal_account_id = $2::uuid where id = $1::uuid",
            )
            .bind(&lease)
            .bind(who)
            .execute(&admin)
            .await
            .unwrap();
        }
    };

    let r = |lease: String, cause: Option<String>, lease_mandate: Option<String>| {
        let (admin, agent, head) = (admin.clone(), agent.clone(), head.clone());
        async move {
            resolve_for_merge(
                &admin,
                &lease,
                &agent,
                Some(&head),
                cause.as_deref(),
                lease_mandate.as_deref(),
            )
            .await
            .unwrap()
        }
    };
    // 모든 관문을 지난다.
    assert_eq!(
        r(by_owner.clone(), Some(head.clone()), None).await,
        (Some(mandate.clone()), "ledger")
    );
    // 깨운 사람을 모르면 닫는다.
    woke_by(None).await;
    assert_eq!(
        r(by_owner.clone(), Some(head.clone()), None).await,
        (None, "gate")
    );
    // 소유자도 맡긴 사람도 아니면 닫는다.
    woke_by(Some(stranger.clone())).await;
    assert_eq!(
        r(by_owner.clone(), Some(head.clone()), None).await,
        (None, "gate")
    );
    woke_by(Some(owner.clone())).await;
    // 다른 에이전트의 임대로는 못 지난다.
    assert_eq!(r(foreign, Some(head.clone()), None).await, (None, "gate"));
    // 임대에 위임장이 있으면 지금 길이다.
    assert_eq!(
        r(by_owner.clone(), Some(head.clone()), Some(mandate.clone())).await,
        (None, "lease_key")
    );
    // 원인 글이 없거나 근삿값으로만 찾으면 지금 길이다.
    assert_eq!(r(by_owner.clone(), None, None).await, (None, "no_cause"));
    let other = one(&admin, MSG, &[&ch, &owner]).await;
    assert_eq!(
        r(by_owner.clone(), Some(other), None).await,
        (None, "imprecise")
    );

    // 줄 찾기는 지금 꼴 그대로 — 머리(head)가 다르면 못 찾고, 위임장이 끝나면 못 찾는다.
    sqlx::query(
        "insert into mandate_line(mandate_id, cap, scope, limits, granted_by, via)          values ($1::uuid, 'merge', 'repo:acme/widgets', '{\"pr\":1,\"head\":\"aaa\"}'::jsonb, $2::uuid, 'button')",
    )
    .bind(&mandate)
    .bind(&owner)
    .execute(&admin)
    .await
    .unwrap();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let act = |h: &'static str| MergeAction {
        repo: "acme/widgets",
        pr: Some(1),
        head: Some(h),
        gh_user: None,
        ci_override: false,
    };
    let hit = |h: &'static str| {
        let (admin, agent, mandate) = (admin.clone(), agent.clone(), mandate.clone());
        async move {
            // 소유자의 줄은 누가 시킨 턴이든 같다 — 없는 임대로 묻는다.
            let lease = "00000000-0000-4000-8000-000000000001";
            find_line(&admin, Some(&mandate), &agent, lease, &act(h), now_ms)
                .await
                .unwrap()
                .is_some()
        }
    };
    assert!(hit("aaa").await);
    assert!(!hit("bbb").await);
    sqlx::query("update mandate set ended_at = now() where id = $1::uuid")
        .bind(&mandate)
        .execute(&admin)
        .await
        .unwrap();
    assert!(!hit("aaa").await);
}
