//! W2 — 찍힌 위임 id(`wake.delegation_id`·`secret_turn_lease.delegation_id`)를 읽어 지금 추론과 견주는 그림자
//! (`delegation_shadow::observe`)가 실제 스키마에서 바르게 판정하는지 본다: 꺼져 있으면 읽지 않음 · 일치 · 불일치 · 찍힌 값 없음(null) ·
//! 둘 이상(many) · 원인 없음 · c1 역할(담당도 위임자도 아님) · c1 닫힘(늦은 보고 자리는 닫혀도 견줌) · 임대에 찍힌 값 · 위임자의 보고처.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::delegation_shadow::{Inferred, Point, READ_PRIVILEGES, enable, observe};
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

/// 찍힌 깨움 행 — `$3` 이 빈 글자면 찍지 않은 행.
const WAKE: &str = "insert into wake(origin, account_id, message_id, reason, wire_id, state, delegation_id) \
     values ('delegation', $1::uuid, $2::uuid, 'delegation', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', \
             nullif($3, '')::uuid)";

#[tokio::test]
async fn shadow_judges_stamped_delegation_against_inference() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 한 번만 읽힌다 — 처음 읽기 전에 정한다(이 시험은 프로세스 하나에서 홀로 돈다).
    unsafe { std::env::set_var("HARKROOM_DELEGATION_THREAD", "shadow") };
    let pool = PgPool::connect(&url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&pool, READ_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");

    let human = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["ds_rs_human"],
    )
    .await;
    const AGENT: &str = "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text";
    let lead = one(&pool, AGENT, &["ds_rs_lead"]).await;
    let worker = one(&pool, AGENT, &["ds_rs_worker"]).await;
    let stranger = one(&pool, AGENT, &["ds_rs_stranger"]).await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&human, "ds-rs-op"],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["ds-rs", &human],
    )
    .await;
    let root_sql = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text";
    let root = one(&pool, root_sql, &[&ch, &human]).await;
    let other_root = one(&pool, root_sql, &[&ch, &human]).await;
    let team = one(
        &pool,
        "insert into agent_team(name, created_by) values ($1, $2::uuid) returning id::text",
        &["ds rs", &human],
    )
    .await;
    // 위임자 → 담당 부름(보고처는 다른 스레드) + 담당 항목.
    let call = || async {
        let msg = one(
            &pool,
            "insert into message(channel_id, author_id, body, kind, meta, thread_root_id) \
             values ($1::uuid, $2::uuid, 'x', 'user', '{\"kind\":\"delegation\"}'::jsonb, $3::uuid) returning id::text",
            &[&ch, &lead, &root],
        )
        .await;
        let d = one(
            &pool,
            "insert into team_delegation(message_id, team_id, lead_account_id, channel_id, thread_root_id, deadline_at, \
                                         report_to_channel_id, report_to_root_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour', $4::uuid, $6::uuid) \
             returning id::text",
            &[&msg, &team, &lead, &ch, &root, &other_root],
        )
        .await;
        exec(
            &pool,
            "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
            &[&d, &worker],
        )
        .await;
        (msg, d)
    };
    let (msg1, d1) = call().await;
    exec(&pool, WAKE, &[&worker, &msg1, &d1]).await;
    let mut conn = pool.acquire().await.unwrap();
    let duties = |v: &[&str]| Inferred::Duties(v.iter().map(|s| s.to_string()).collect());
    let see = |point, agent: String, cause: Option<String>, inferred| {
        let pool = pool.clone();
        let (ch, root) = (ch.clone(), root.clone());
        async move {
            let mut c = pool.acquire().await.unwrap();
            observe(
                &mut c,
                point,
                &agent,
                cause.as_deref(),
                &ch,
                &root,
                inferred,
            )
            .await
        }
    };

    // ① 켜기 전(권한 확인 전)에는 아무것도 읽지 않는다.
    assert_eq!(
        observe(
            &mut conn,
            Point::Close,
            &worker,
            Some(&msg1),
            &ch,
            &root,
            duties(&[&d1])
        )
        .await,
        None
    );
    enable();

    // ② 담당 턴 — 지금 추론이 그 위임 하나를 골랐으면 같다, 하나 더 골랐으면 다르다.
    let w = || worker.clone();
    let m1 = || Some(msg1.clone());
    assert_eq!(
        see(Point::Close, w(), m1(), duties(&[&d1.to_uppercase()])).await,
        Some("same")
    );
    assert_eq!(
        see(
            Point::Update,
            w(),
            m1(),
            duties(&[&d1, "00000000-0000-4000-8000-00000000beef"])
        )
        .await,
        Some("differ")
    );
    // 부모 자리 — 앵커 스레드의 받은 위임.
    assert_eq!(
        see(Point::Parent, w(), m1(), Inferred::Parent(Some(d1.clone()))).await,
        Some("same")
    );

    // ③ 찍힌 값이 없는 깨움 행 → null(c2), 원인 글이 없으면 no_cause.
    let (msg2, d2) = call().await;
    exec(&pool, WAKE, &[&worker, &msg2, ""]).await;
    assert_eq!(
        see(Point::Close, w(), Some(msg2.clone()), duties(&[&d2])).await,
        Some("null")
    );
    assert_eq!(
        see(Point::Close, w(), None, duties(&[&d2])).await,
        Some("no_cause")
    );

    // ④ 한 (에이전트, 글)에 서로 다른 위임이 둘 → many. 닫힌 앞 깨움 행의 값도 센다.
    exec(
        &pool,
        "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and message_id = $2::uuid",
        &[&worker, &msg2],
    )
    .await;
    exec(&pool, WAKE, &[&worker, &msg2, &d2]).await;
    exec(
        &pool,
        "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and message_id = $2::uuid \
           and state = 'pending'",
        &[&worker, &msg2],
    )
    .await;
    exec(&pool, WAKE, &[&worker, &msg2, &d1]).await;
    assert_eq!(
        see(Point::Close, w(), Some(msg2.clone()), duties(&[&d2])).await,
        Some("many")
    );

    // ⑤ c1 역할 — 담당도 위임자도 아닌 계정의 깨움 행에 그 위임이 찍혀 있으면 믿지 않는다.
    exec(&pool, WAKE, &[&stranger, &msg1, &d1]).await;
    assert_eq!(
        see(Point::Close, stranger.clone(), m1(), duties(&[&d1])).await,
        Some("c1_role")
    );

    // ⑥ 임대에 찍힌 값도 읽는다(살아 있는 임대만) — 위임자의 결말 턴: 보고처는 그 위임의 보고처.
    let (msg3, d3) = call().await;
    exec(
        &pool,
        "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                        created_at, expires_at, last_renewed_at, delegation_id) \
         values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now(), now() + interval '1 hour', now(), \
                 $6::uuid)",
        &[&lead, &op, &msg3, &ch, &root, &d3],
    )
    .await;
    let rt = Inferred::ReportTo(Some((ch.clone(), other_root.clone())));
    assert_eq!(
        see(
            Point::ReportTo,
            lead.clone(),
            Some(msg3.clone()),
            rt.clone()
        )
        .await,
        Some("same")
    );
    assert_eq!(
        see(
            Point::ReportTo,
            lead.clone(),
            Some(msg3.clone()),
            Inferred::ReportTo(None)
        )
        .await,
        Some("differ")
    );
    // 끝난 임대는 읽지 않는다 → null.
    exec(
        &pool,
        "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid and cause_message_id = $2::uuid",
        &[&lead, &msg3],
    )
    .await;
    assert_eq!(
        see(Point::ReportTo, lead.clone(), Some(msg3.clone()), rt).await,
        Some("null")
    );

    // ⑦ c1 닫힘 — 담당 몫이 닫힌 위임은 닫기 자리에서 믿지 않지만, 늦은 보고 자리는 닫힌 것이 정상이라 위임자를 견준다.
    exec(
        &pool,
        "update team_delegation_item set outcome = 'closed', closed_reason = 'delegator_close', closed_at = now() where delegation_id = $1::uuid",
        &[&d1],
    )
    .await;
    assert_eq!(
        see(Point::Close, w(), m1(), duties(&[&d1])).await,
        Some("c1_closed")
    );
    assert_eq!(
        see(
            Point::Late,
            w(),
            m1(),
            Inferred::Lead(Some(lead.to_uppercase()))
        )
        .await,
        Some("same")
    );
    assert_eq!(
        see(
            Point::Late,
            w(),
            m1(),
            Inferred::Lead(Some(stranger.clone()))
        )
        .await,
        Some("differ")
    );

    // ⑧ 판정은 세이브포인트 안에서 돌아 부른 쪽 tx 를 깨지 않는다 — 원인이 uuid 가 아니어도.
    let mut tx = pool.begin().await.unwrap();
    assert_eq!(
        observe(
            &mut tx,
            Point::Close,
            &worker,
            Some("not-a-uuid"),
            &ch,
            &root,
            duties(&[])
        )
        .await,
        Some("no_cause")
    );
    observe(
        &mut tx,
        Point::Close,
        &worker,
        Some(&msg1),
        &ch,
        &root,
        duties(&[]),
    )
    .await;
    sqlx::query("select 1").execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
}
