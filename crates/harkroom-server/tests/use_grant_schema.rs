//! 사용 허용 표(268)의 제약을 실제 스키마에서 본다: 살아 있는 줄은 (에이전트, 대상, 채널)마다 하나(null 도 같은 값) ·
//! 거둔 뒤 다시 주면 새 줄 · 넓은 대상은 1단계·항목 없음 · 대상 id 는 사람·묶음 줄에만 · 배열에 빈 칸 없음 ·
//! 옛 범위 기록은 첫 기록이 남음 · 임대의 단계·항목 칸은 같이 차거나 같이 빔.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use sqlx::PgPool;

/// 문장을 돌려 어긴 제약 이름을 돌려준다(통과면 None).
async fn broke(pool: &PgPool, sql: &'static str, binds: &[&str]) -> Option<String> {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    match q.execute(pool).await {
        Ok(_) => None,
        Err(e) => Some(
            e.as_database_error()
                .and_then(|d| d.constraint())
                .unwrap_or_else(|| panic!("not a constraint error: {e}"))
                .to_string(),
        ),
    }
}

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

#[tokio::test]
async fn use_grant_constraints_hold() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let alice = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["ug_rs_alice"],
    )
    .await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &["ug_rs_agent"],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["ug-rs", &alice],
    )
    .await;

    // 사람 줄: 3단계 + 항목.
    const PERSON: &str = "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage, secret_ids, mcp_servers, memory, granted_by) \
         values ($1::uuid, 'person', $2::uuid, 3, array[gen_random_uuid()], array['example'], true, $2::uuid)";
    assert_eq!(broke(&pool, PERSON, &[&agent, &alice]).await, None);
    // 같은 자리(채널 없음)에 살아 있는 줄 둘은 안 된다 — null 도 같은 값으로 친다.
    const PERSON_BARE: &str = "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage) values ($1::uuid, 'person', $2::uuid, 1)";
    assert_eq!(
        broke(&pool, PERSON_BARE, &[&agent, &alice])
            .await
            .as_deref(),
        Some("agent_use_grant_live_uniq")
    );
    // 채널 한정 줄은 따로 선다.
    const PERSON_CH: &str = "insert into agent_use_grant(agent_id, subject_kind, subject_id, channel_id, stage) \
         values ($1::uuid, 'person', $2::uuid, $3::uuid, 1)";
    assert_eq!(broke(&pool, PERSON_CH, &[&agent, &alice, &ch]).await, None);
    // 거둔 뒤 다시 주면 새 줄이고, 거둔 줄은 남는다.
    const REVOKE: &str = "update agent_use_grant set revoked_at = now(), revoked_by = $2::uuid \
         where agent_id = $1::uuid and subject_kind = 'person' and channel_id is null and revoked_at is null";
    assert_eq!(broke(&pool, REVOKE, &[&agent, &alice]).await, None);
    assert_eq!(broke(&pool, PERSON_BARE, &[&agent, &alice]).await, None);
    assert_eq!(
        one(
            &pool,
            "select count(*)::text from agent_use_grant where agent_id = $1::uuid and subject_kind = 'person' and channel_id is null",
            &[&agent]
        )
        .await,
        "2"
    );

    // 넓은 대상: 1단계·항목 없음만. 대상 id 는 없다.
    const ANYONE: &str =
        "insert into agent_use_grant(agent_id, subject_kind, stage) values ($1::uuid, 'anyone', 1)";
    assert_eq!(broke(&pool, ANYONE, &[&agent]).await, None);
    assert_eq!(
        broke(&pool, ANYONE, &[&agent]).await.as_deref(),
        Some("agent_use_grant_live_uniq")
    );
    const MEMBERS: &str = "insert into agent_use_grant(agent_id, subject_kind, channel_id, stage) values ($1::uuid, 'channel_members', $2::uuid, 1)";
    assert_eq!(broke(&pool, MEMBERS, &[&agent, &ch]).await, None);
    for (sql, want) in [
        (
            "insert into agent_use_grant(agent_id, subject_kind, channel_id, stage) values ($1::uuid, 'anyone', $2::uuid, 2)",
            "agent_use_grant_wide_is_bare",
        ),
        (
            "insert into agent_use_grant(agent_id, subject_kind, channel_id, stage, memory) values ($1::uuid, 'anyone', $2::uuid, 1, true)",
            "agent_use_grant_wide_is_bare",
        ),
        (
            "insert into agent_use_grant(agent_id, subject_kind, channel_id, stage, mcp_servers) values ($1::uuid, 'anyone', $2::uuid, 1, array['example'])",
            "agent_use_grant_wide_is_bare",
        ),
        (
            "insert into agent_use_grant(agent_id, subject_kind, channel_id, stage, secret_ids) values ($1::uuid, 'anyone', $2::uuid, 1, array[gen_random_uuid()])",
            "agent_use_grant_wide_is_bare",
        ),
        (
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, channel_id, stage) values ($1::uuid, 'anyone', gen_random_uuid(), $2::uuid, 1)",
            "agent_use_grant_subject_shape",
        ),
        (
            "insert into agent_use_grant(agent_id, subject_kind, channel_id, stage) values ($1::uuid, 'group', $2::uuid, 1)",
            "agent_use_grant_subject_shape",
        ),
        (
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, channel_id, stage) values ($1::uuid, 'group', gen_random_uuid(), $2::uuid, 4)",
            "agent_use_grant_stage_check",
        ),
        (
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, channel_id, stage, mcp_servers) values ($1::uuid, 'group', gen_random_uuid(), $2::uuid, 1, array[null]::text[])",
            "agent_use_grant_arrays_flat",
        ),
        (
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, channel_id, stage, mcp_servers) values ($1::uuid, 'group', gen_random_uuid(), $2::uuid, 1, array[['a'],['b']])",
            "agent_use_grant_arrays_flat",
        ),
        (
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, channel_id, stage, revoked_by) values ($1::uuid, 'group', gen_random_uuid(), $2::uuid, 1, $1::uuid)",
            "agent_use_grant_revoke_shape",
        ),
        (
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, channel_id, stage) values ($1::uuid, 'team', gen_random_uuid(), $2::uuid, 1)",
            "agent_use_grant_subject_kind_check",
        ),
    ] {
        assert_eq!(
            broke(&pool, sql, &[&agent, &ch]).await.as_deref(),
            Some(want),
            "{sql}"
        );
    }

    // 옛 범위 기록: 두 번 적어도 첫 기록이 남는다.
    const ORIGINAL: &str = "insert into invoke_scope_original(target_kind, target_id, original) \
         values ('agent', $1::uuid, $2::jsonb) on conflict do nothing";
    assert_eq!(
        broke(
            &pool,
            ORIGINAL,
            &[&agent, r#"{"invoke_scope":"community"}"#]
        )
        .await,
        None
    );
    assert_eq!(
        broke(&pool, ORIGINAL, &[&agent, r#"{"invoke_scope":"owner"}"#]).await,
        None
    );
    assert_eq!(
        one(
            &pool,
            "select original->>'invoke_scope' from invoke_scope_original where target_kind = 'agent' and target_id = $1::uuid",
            &[&agent]
        )
        .await,
        "community"
    );

    // 임대의 단계·항목 칸: 같이 차거나 같이 비고, 이긴 줄은 단계가 있을 때만.
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
        &[&alice, "ug-rs-op"],
    )
    .await;
    let msg = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
        &[&ch, &alice],
    )
    .await;
    let lease = one(
        &pool,
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
         values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, now() + interval '5 minutes') returning id::text",
        &[&agent, &op, &msg, &ch],
    )
    .await;
    for (sql, want) in [
        (
            "update secret_turn_lease set use_stage = 2 where id = $1::uuid",
            Some("secret_turn_lease_use_envelope_shape"),
        ),
        (
            "update secret_turn_lease set use_grant_id = gen_random_uuid() where id = $1::uuid",
            Some("secret_turn_lease_use_envelope_shape"),
        ),
        (
            r#"update secret_turn_lease set use_stage = 4, use_items = '{"secrets":[],"apis":[],"memory":false,"mcp":[]}' where id = $1::uuid"#,
            Some("secret_turn_lease_use_stage_range"),
        ),
        (
            r#"update secret_turn_lease set use_stage = 2, use_items = '{"secrets":[],"apis":[],"memory":false,"mcp":[]}', use_grant_id = gen_random_uuid() where id = $1::uuid"#,
            None,
        ),
    ] {
        assert_eq!(broke(&pool, sql, &[&lease]).await.as_deref(), want, "{sql}");
    }

    // 채널이 지워지면 그 채널 한정 줄도 지워진다.
    let gone = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["ug-rs-gone", &alice],
    )
    .await;
    assert_eq!(broke(&pool, MEMBERS, &[&agent, &gone]).await, None);
    sqlx::query("delete from channel where id = $1::uuid")
        .bind(&gone)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        one(
            &pool,
            "select count(*)::text from agent_use_grant where channel_id = $1::uuid",
            &[&gone]
        )
        .await,
        "0"
    );
}
