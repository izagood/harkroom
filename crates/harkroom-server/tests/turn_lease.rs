//! 턴 임대(`core::turn_lease`, S5.3 C6b)가 TS `secretAccess.ts` 의 `issueTurnLease`·`renewTurnLease`·`endTurnLease` 와 같은 판정을
//! 하는지 실제 Postgres 로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! - `HARKROOM_TEST_WRITE_DATABASE_URL` 이 있으면 임대 쓰기는 그 역할(`TURN_LEASE_PRIVILEGES` 만 가진 쓰기 역할)로 한다.
//! - `HARKROOM_TURN_LEASE_DUAL=<agent id>:<operator id>` 면 동시 발급 모드 — TS 가 깔아 둔 부름 전부에 TS 와 **동시에** 임대를
//!   청하고 받은 수·거절 수만 찍는다(판정은 TS 쪽: 부름마다 살아 있는 임대가 정확히 하나인가).
use harkroom_server::core::turn_lease::{Issue, TURN_LEASE_PRIVILEGES, end, issue, renew};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use std::str::FromStr;

async fn account(admin: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn operator(admin: &PgPool, owner: &str, name: &str) -> String {
    sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5(random()::text)) returning id::text",
    )
    .bind(owner)
    .bind(name)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 사람이 쓴 글 하나와, 그 글로 에이전트를 부른 인박스 항목(`age` 만큼 전).
async fn called(admin: &PgPool, ch: &str, author: &str, agent: &str, age: &str) -> String {
    let m: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
    )
    .bind(ch)
    .bind(author)
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
         values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - $3::interval)",
    )
    .bind(agent)
    .bind(&m)
    .bind(age)
    .execute(admin)
    .await
    .unwrap();
    m
}

/// 같은 글로 그 계정을 다시 깨운 깨움 행(지금 시각).
async fn rewake(admin: &PgPool, account: &str, message: &str, state: &str) {
    sqlx::query(
        "insert into wake(origin, account_id, message_id, reason, wire_id, state) \
         values ('delegation_done', $1::uuid, $2::uuid, 'delegation_done', nextval(pg_get_serial_sequence('inbox', 'id')), $3)",
    )
    .bind(account)
    .bind(message)
    .bind(state)
    .execute(admin)
    .await
    .unwrap();
}

async fn live(admin: &PgPool, agent: &str, cause: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from secret_turn_lease where agent_id = $1::uuid and cause_message_id = $2::uuid and ended_at is null",
    )
    .bind(agent)
    .bind(cause)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 켜짐·승인·사람 세션으로 만든 자동화(위임장 ⑤b 가 키를 줄 수 있는 꼴).
async fn automation(admin: &PgPool, owner: &str, ch: &str) -> String {
    sqlx::query_scalar(
        "insert into automation(owner_id, channel_id, name, body, trigger, approved_at, enabled, mandate_session_at) \
         values ($1::uuid, $2::uuid, 'n', 'b', '{}'::jsonb, now(), true, now()) returning id::text",
    )
    .bind(owner)
    .bind(ch)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 그 자동화의 정기 회차 글(meta.automation)과 회차 행, 그 글로 에이전트를 부른 인박스 항목.
async fn auto_called(
    admin: &PgPool,
    ch: &str,
    author: &str,
    agent: &str,
    automation_id: &str,
    key: &str,
) -> String {
    let m = called(admin, ch, author, agent, "1 minute").await;
    sqlx::query("update message set meta = jsonb_build_object('automation', jsonb_build_object('id', $2::text)) where id = $1::uuid")
        .bind(&m)
        .bind(automation_id)
        .execute(admin)
        .await
        .unwrap();
    sqlx::query(
        "insert into automation_run(automation_id, event_key, trigger_kind, status, message_id, initiated_by) \
         values ($1::uuid, $2, 'schedule', 'sent', $3::uuid, null)",
    )
    .bind(automation_id)
    .bind(key)
    .bind(&m)
    .execute(admin)
    .await
    .unwrap();
    m
}

async fn lease_mandate(admin: &PgPool, lease_id: &str) -> Option<String> {
    sqlx::query_scalar("select mandate_id::text from secret_turn_lease where id = $1::uuid")
        .bind(lease_id)
        .fetch_one(admin)
        .await
        .unwrap()
}

fn ok(i: Issue) -> harkroom_server::core::turn_lease::Issued {
    match i {
        Issue::Ok(x) => x,
        other => panic!("expected a lease, got {other:?}"),
    }
}

#[tokio::test]
async fn turn_lease_like_ts() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let opts = PgConnectOptions::from_str(&write_url)
        .unwrap()
        .application_name("harkroom-turn-lease-dual");
    let w = PgPoolOptions::new()
        .max_connections(4)
        .connect_with(opts)
        .await
        .unwrap();
    let missing = harkroom_server::write::missing_in(&w, TURN_LEASE_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");

    if let Ok(dual) = std::env::var("HARKROOM_TURN_LEASE_DUAL") {
        let (agent, op) = dual.split_once(':').expect("<agent>:<operator>");
        // TS 와 **같은 차례**로, 넷씩 나란히 — 같은 부름을 두고 계속 맞붙는다. 출발은 TS 가 쥔 출발 잠금이 풀릴 때 같이 한다.
        let causes: Vec<String> = sqlx::query_scalar(
            "select message_id::text from wake where account_id = $1::uuid and state <> 'canceled' order by created_at, message_id",
        )
        .bind(agent)
        .fetch_all(&admin)
        .await
        .unwrap();
        let mut gate = admin.acquire().await.unwrap();
        sqlx::query("select pg_advisory_lock(hashtext('turn-lease-dual-start'))")
            .execute(&mut *gate)
            .await
            .unwrap();
        sqlx::query("select pg_advisory_unlock(hashtext('turn-lease-dual-start'))")
            .execute(&mut *gate)
            .await
            .unwrap();
        let (mut got, mut used, mut other) = (0usize, 0usize, 0usize);
        for chunk in causes.chunks(4) {
            let tasks: Vec<_> = chunk
                .iter()
                .map(|c| {
                    let (w, a, o, c) = (w.clone(), agent.to_string(), op.to_string(), c.clone());
                    tokio::spawn(async move { issue(&w, &a, &o, &c, None).await })
                })
                .collect();
            for t in tasks {
                // 오류(예: 23505 색인 충돌)는 줄 세우기가 깨졌다는 뜻 — 그대로 터뜨린다.
                match t.await.unwrap().unwrap() {
                    Issue::Ok(_) => got += 1,
                    Issue::LeaseUsed => used += 1,
                    _ => other += 1,
                }
            }
        }
        println!("turn-lease-dual rust issued {got} used {used} other {other}");
        return;
    }

    let human = account(&admin, "tl_human", "human").await;
    let agent = account(&admin, "tl_agent", "agent").await;
    let op = operator(&admin, &human, "op-a").await;
    let op2 = operator(&admin, &human, "op-b").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('tl-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();

    // 발급: 채널·스레드는 글에서, principal 은 사람 글의 작성자, 수명 35분, 토큰은 해시만.
    let m1 = called(&admin, &ch, &human, &agent, "5 seconds").await;
    let l1 = ok(issue(&w, &agent, &op, &m1, None).await.unwrap());
    assert_eq!(l1.channel_id, ch);
    assert_eq!(l1.thread_root_id, m1);
    assert!(l1.reissue.is_none());
    assert!(
        (4..=10).contains(&l1.waited_sec),
        "waited {}",
        l1.waited_sec
    );
    let (principal, hash_ok, ttl_ok, beat_ok): (Option<String>, bool, bool, bool) = sqlx::query_as(
        "select principal_account_id::text, token_hash = encode(sha256(convert_to($2, 'UTF8')), 'hex'), \
                expires_at - created_at = interval '35 minutes', last_renewed_at = created_at \
           from secret_turn_lease where id = $1::uuid",
    )
    .bind(&l1.lease_id)
    .bind(&l1.token)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(principal.as_deref(), Some(human.as_str()));
    assert!(hash_ok && ttl_ok && beat_ok);
    assert!(
        l1.expires_at.ends_with('Z') && l1.expires_at.len() == 24,
        "{}",
        l1.expires_at
    );

    // 부름당 한 번 — 박동이 살아 있으면 같은 오퍼레이터도 다시 못 받는다.
    assert_eq!(
        issue(&w, &agent, &op, &m1, None).await.unwrap(),
        Issue::LeaseUsed
    );

    // 불리지 않은 것: 인박스 없음 · 읽음 처리됨 · 6시간 넘음 · 지운 글.
    let no_inbox: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
    )
    .bind(&ch)
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(
        issue(&w, &agent, &op, &no_inbox, None).await.unwrap(),
        Issue::NotInvoked
    );
    let read = called(&admin, &ch, &human, &agent, "1 minute").await;
    sqlx::query("update wake set state = 'done', closed_at = now() where message_id = $1::uuid")
        .bind(&read)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        issue(&w, &agent, &op, &read, None).await.unwrap(),
        Issue::NotInvoked
    );
    let old = called(&admin, &ch, &human, &agent, "6 hours 1 minute").await;
    assert_eq!(
        issue(&w, &agent, &op, &old, None).await.unwrap(),
        Issue::CallTooOld,
        "막은 것이 나이뿐이면 까닭을 가른다"
    );
    sqlx::query("update wake set state = 'done', closed_at = now() where message_id = $1::uuid")
        .bind(&old)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        issue(&w, &agent, &op, &old, None).await.unwrap(),
        Issue::NotInvoked,
        "오래됐어도 이미 닫힌 부름은 나이 탓이 아니다"
    );
    let gone = called(&admin, &ch, &human, &agent, "1 minute").await;
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(&gone)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        issue(&w, &agent, &op, &gone, None).await.unwrap(),
        Issue::NotInvoked
    );

    // 늘리기: 토큰·오퍼레이터가 맞아야 한다. 지금+10분과 발급+70분 중 이른 쪽, 이미 더 길면 그대로.
    assert_eq!(
        renew(&w, &l1.lease_id, "wrong", &agent, &op).await.unwrap(),
        None
    );
    assert_eq!(
        renew(&w, &l1.lease_id, &l1.token, &agent, &op2)
            .await
            .unwrap(),
        None
    );
    let kept = renew(&w, &l1.lease_id, &l1.token, &agent, &op)
        .await
        .unwrap();
    assert_eq!(
        kept.as_deref(),
        Some(l1.expires_at.as_str()),
        "35분 > 지금+10분이면 그대로"
    );
    sqlx::query(
        "update secret_turn_lease set created_at = now() - interval '65 minutes', expires_at = now() + interval '1 minute' where id = $1::uuid",
    )
    .bind(&l1.lease_id)
    .execute(&admin)
    .await
    .unwrap();
    renew(&w, &l1.lease_id, &l1.token, &agent, &op)
        .await
        .unwrap()
        .expect("renewed");
    let capped: bool = sqlx::query_scalar(
        "select expires_at = created_at + interval '70 minutes' and last_renewed_at > created_at from secret_turn_lease where id = $1::uuid",
    )
    .bind(&l1.lease_id)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(capped, "70분 상한");
    // 위에서 발급 시각을 65분 전으로 민 것을 되돌린다 — 아래 「끝난 부름」 판정은 깨움이 임대보다 먼저 선 보통 순서를 본다.
    sqlx::query("update secret_turn_lease set created_at = now() where id = $1::uuid")
        .bind(&l1.lease_id)
        .execute(&admin)
        .await
        .unwrap();

    // 끝내기: 토큰이 맞아야, 한 번만. 끝난 임대는 늘지 않는다.
    assert!(!end(&w, &l1.lease_id, "wrong", &agent).await.unwrap());
    assert!(!end(&w, &l1.lease_id, &l1.token, &human).await.unwrap());
    assert!(end(&w, &l1.lease_id, &l1.token, &agent).await.unwrap());
    assert!(!end(&w, &l1.lease_id, &l1.token, &agent).await.unwrap());
    assert_eq!(
        renew(&w, &l1.lease_id, &l1.token, &agent, &op)
            .await
            .unwrap(),
        None
    );
    // 끝난 부름은 다시 못 받는다(S1).
    assert_eq!(
        issue(&w, &agent, &op, &m1, None).await.unwrap(),
        Issue::LeaseUsed
    );

    // SF-A — 끝난 임대 **뒤에 새로 선** 열린 깨움 행은 새 부름이다(같은 글로 다시 깨움: 자기 조각의 결말 깨움).
    // 닫힌 깨움은 새 부름이 아니다.
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    rewake(&admin, &agent, &m1, "done").await;
    rewake(&admin, &agent, &m1, "canceled").await;
    assert_eq!(
        issue(&w, &agent, &op, &m1, None).await.unwrap(),
        Issue::LeaseUsed,
        "닫힌 깨움은 새 부름이 아니다"
    );
    // 열린 깨움이 서면 새 임대 — 다른 오퍼레이터도 받고, 다시 주기가 아니다(reissue 없음).
    rewake(&admin, &agent, &m1, "pending").await;
    let r1 = ok(issue(&w, &agent, &op2, &m1, None).await.unwrap());
    assert!(r1.reissue.is_none());
    assert_ne!(r1.lease_id, l1.lease_id);
    assert_eq!(live(&admin, &agent, &m1).await, 1);
    let (r1_link, r1_principal): (Option<String>, Option<String>) = sqlx::query_as(
        "select reissue_of::text, principal_account_id::text from secret_turn_lease where id = $1::uuid",
    )
    .bind(&r1.lease_id)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(r1_link, None);
    assert_eq!(
        r1_principal.as_deref(),
        Some(human.as_str()),
        "principal 은 글에서 다시 계산"
    );
    // 살아 있는 동안은 같은 깨움으로 또 못 받는다.
    assert_eq!(
        issue(&w, &agent, &op2, &m1, None).await.unwrap(),
        Issue::LeaseUsed
    );
    // 끝난 뒤에도 못 받는다 — 그 깨움은 이 임대보다 먼저 섰다(깨움 하나에 새 임대 하나).
    assert!(end(&w, &r1.lease_id, &r1.token, &agent).await.unwrap());
    assert_eq!(
        issue(&w, &agent, &op2, &m1, None).await.unwrap(),
        Issue::LeaseUsed,
        "깨움 하나에 새 임대 하나"
    );
    // 앞 임대가 살아 있을 때 선 깨움: 그 임대가 끝나기 전에는 못 받고, 끝나면 받는다.
    let m_live = called(&admin, &ch, &human, &agent, "1 minute").await;
    let lv = ok(issue(&w, &agent, &op, &m_live, None).await.unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    rewake(&admin, &agent, &m_live, "delivered").await;
    assert_eq!(
        issue(&w, &agent, &op, &m_live, None).await.unwrap(),
        Issue::LeaseUsed,
        "앞 임대가 살아 있다"
    );
    assert!(end(&w, &lv.lease_id, &lv.token, &agent).await.unwrap());
    let lv2 = ok(issue(&w, &agent, &op, &m_live, None).await.unwrap());
    assert!(lv2.reissue.is_none());
    assert_eq!(live(&admin, &agent, &m_live).await, 1);
    // 남의 깨움 행은 세지 않는다.
    assert!(end(&w, &lv2.lease_id, &lv2.token, &agent).await.unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    rewake(&admin, &human, &m_live, "pending").await;
    assert_eq!(
        issue(&w, &agent, &op, &m_live, None).await.unwrap(),
        Issue::LeaseUsed,
        "남의 깨움 행"
    );
    // 한 글에 주는 임대 수에는 상한이 없다 — 새 깨움 행마다 새 임대(예전 상한 8 을 넘어도 준다).
    for _ in 0..10 {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        rewake(&admin, &agent, &m_live, "pending").await;
        let x = ok(issue(&w, &agent, &op, &m_live, None).await.unwrap());
        assert!(x.reissue.is_none());
        assert!(end(&w, &x.lease_id, &x.token, &agent).await.unwrap());
    }
    // 깨움 행 없이는 여전히 못 받는다(깨움 하나에 새 임대 하나).
    assert_eq!(
        issue(&w, &agent, &op, &m_live, None).await.unwrap(),
        Issue::LeaseUsed,
        "깨움 없이는 새 임대 없음"
    );
    // 운영 모양 — 에이전트가 쓴 위임 글(principal = 사람). 첫 깨움은 읽혀 닫히고, 그 뒤에 선 결말 깨움이 새 임대의 원인 줄이 된다.
    let m_piece: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, principal_account_id) \
         values ($1::uuid, $2::uuid, 'piece', 'user', $3::uuid) returning id::text",
    )
    .bind(&ch)
    .bind(&agent)
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
         values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
    )
    .bind(&agent)
    .bind(&m_piece)
    .execute(&admin)
    .await
    .unwrap();
    let p1 = ok(issue(&w, &agent, &op, &m_piece, None).await.unwrap());
    sqlx::query("update wake set state = 'done', closed_at = now() where message_id = $1::uuid")
        .bind(&m_piece)
        .execute(&admin)
        .await
        .unwrap();
    assert!(end(&w, &p1.lease_id, &p1.token, &agent).await.unwrap());
    assert_eq!(
        issue(&w, &agent, &op, &m_piece, None).await.unwrap(),
        Issue::NotInvoked,
        "열린 깨움이 없으면 불리지 않은 것이다"
    );
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    rewake(&admin, &agent, &m_piece, "pending").await;
    let p2 = ok(issue(&w, &agent, &op, &m_piece, None).await.unwrap());
    assert!(p2.reissue.is_none());
    let p2_principal: Option<String> = sqlx::query_scalar(
        "select principal_account_id::text from secret_turn_lease where id = $1::uuid",
    )
    .bind(&p2.lease_id)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(
        p2_principal.as_deref(),
        Some(human.as_str()),
        "결말 깨움으로 받은 임대의 principal 은 글의 principal"
    );
    // 알려진 한계 — 다시 주기 상한은 그 글의 임대 전체를 센다: 임대가 셋이면 박동이 끊겨도 다시 주지 않는다.
    assert!(end(&w, &p2.lease_id, &p2.token, &agent).await.unwrap());
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    rewake(&admin, &agent, &m_piece, "pending").await;
    let p3 = ok(issue(&w, &agent, &op, &m_piece, None).await.unwrap());
    sqlx::query("update secret_turn_lease set last_renewed_at = now() - interval '1 hour' where id = $1::uuid")
        .bind(&p3.lease_id)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        issue(&w, &agent, &op, &m_piece, None).await.unwrap(),
        Issue::LeaseUsed,
        "임대 셋 뒤에는 다시 주기가 없다"
    );

    // 만료된 임대는 늘지 않는다.
    let m_exp = called(&admin, &ch, &human, &agent, "1 minute").await;
    let l_exp = ok(issue(&w, &agent, &op, &m_exp, None).await.unwrap());
    sqlx::query(
        "update secret_turn_lease set expires_at = now() - interval '1 second' where id = $1::uuid",
    )
    .bind(&l_exp.lease_id)
    .execute(&admin)
    .await
    .unwrap();
    assert_eq!(
        renew(&w, &l_exp.lease_id, &l_exp.token, &agent, &op)
            .await
            .unwrap(),
        None
    );

    // 다시 주기(157) — 박동이 6분 끊김: 같은 오퍼레이터만, 옛 임대는 끝나고 새 임대가 옛 것을 가리킨다.
    let m2 = called(&admin, &ch, &human, &agent, "1 minute").await;
    let a = ok(issue(&w, &agent, &op, &m2, None).await.unwrap());
    sqlx::query("update secret_turn_lease set last_renewed_at = now() - interval '5 minutes 59 seconds' where id = $1::uuid")
        .bind(&a.lease_id)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        issue(&w, &agent, &op, &m2, None).await.unwrap(),
        Issue::LeaseUsed,
        "6분 전엔 안 준다"
    );
    sqlx::query("update secret_turn_lease set last_renewed_at = now() - interval '6 minutes 1 second' where id = $1::uuid")
        .bind(&a.lease_id)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        issue(&w, &agent, &op2, &m2, None).await.unwrap(),
        Issue::LeaseUsed,
        "다른 오퍼레이터"
    );
    let b = ok(issue(&w, &agent, &op, &m2, None).await.unwrap());
    let r = b.reissue.clone().expect("reissue");
    assert_eq!(r.old_lease_id, a.lease_id);
    assert_eq!(r.via, "stale_beat");
    assert!(
        (361..=370).contains(&r.since_last_beat_sec),
        "{}",
        r.since_last_beat_sec
    );
    let (old_ended, link): (bool, Option<String>) = sqlx::query_as(
        "select (select ended_at is not null from secret_turn_lease where id = $1::uuid), \
                (select reissue_of::text from secret_turn_lease where id = $2::uuid)",
    )
    .bind(&a.lease_id)
    .bind(&b.lease_id)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(old_ended);
    assert_eq!(link.as_deref(), Some(a.lease_id.as_str()));
    assert_eq!(live(&admin, &agent, &m2).await, 1);

    // 스레드 임대를 옛 박동 뒤에 넘겨받은 러너는 문턱 없이 받는다 — holder 가 맞을 때만.
    sqlx::query(
        "insert into agent_thread_claim(agent_id, channel_id, thread_root_id, holder, claimed_at, expires_at) \
         values ($1::uuid, $2::uuid, $3::uuid, 'h2', now() + interval '1 second', now() + interval '90 seconds')",
    )
    .bind(&agent)
    .bind(&ch)
    .bind(&m2)
    .execute(&admin)
    .await
    .unwrap();
    assert_eq!(
        issue(&w, &agent, &op, &m2, Some("h1")).await.unwrap(),
        Issue::LeaseUsed
    );
    assert_eq!(
        issue(&w, &agent, &op, &m2, None).await.unwrap(),
        Issue::LeaseUsed
    );
    let c = ok(issue(&w, &agent, &op, &m2, Some("h2")).await.unwrap());
    assert_eq!(c.reissue.as_ref().map(|r| r.via), Some("thread_claim"));
    // 행이 셋 — 다시 주기 상한(2)에 닿았다.
    sqlx::query("update secret_turn_lease set last_renewed_at = now() - interval '1 hour' where id = $1::uuid")
        .bind(&c.lease_id)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        issue(&w, &agent, &op, &m2, None).await.unwrap(),
        Issue::LeaseUsed,
        "다시 주기 상한"
    );

    // 위임장: 원인 글의 위임은 이 에이전트 소유자의 것일 때만 붙는다.
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(&human)
    .execute(&admin)
    .await
    .unwrap();
    let m3 = called(&admin, &ch, &human, &agent, "1 minute").await;
    let mandate: String = sqlx::query_scalar(
        "insert into mandate(owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
         values ($1::uuid, $1::uuid, $3::uuid, $2::uuid, $3::uuid) returning id::text",
    )
    .bind(&human)
    .bind(&ch)
    .bind(&m3)
    .fetch_one(&admin)
    .await
    .unwrap();
    sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
        .bind(&m3)
        .bind(&mandate)
        .execute(&admin)
        .await
        .unwrap();
    let l3 = ok(issue(&w, &agent, &op, &m3, None).await.unwrap());
    let got: Option<String> =
        sqlx::query_scalar("select mandate_id::text from secret_turn_lease where id = $1::uuid")
            .bind(&l3.lease_id)
            .fetch_one(&admin)
            .await
            .unwrap();
    assert_eq!(got.as_deref(), Some(mandate.as_str()));

    // 자동화 회차 글(⑤b) — 키를 줄 수 없는 회차(승인 전·사람이 아닌 길로 돌린 회차)는 위임장 없이 임대만 나간다.
    let m4 = called(&admin, &ch, &human, &agent, "1 minute").await;
    sqlx::query(
        "with a as (insert into automation(owner_id, channel_id, name, body, trigger) values ($1::uuid, $2::uuid, 'n', 'b', '{}'::jsonb) returning id) \
         insert into automation_run(automation_id, event_key, trigger_kind, message_id) select id, 'k', 'manual', $3::uuid from a",
    )
    .bind(&human)
    .bind(&ch)
    .bind(&m4)
    .execute(&admin)
    .await
    .unwrap();
    let l4 = ok(issue(&w, &agent, &op, &m4, None).await.unwrap());
    assert_eq!(lease_mandate(&admin, &l4.lease_id).await, None);

    // 키를 주는 회차: 켜짐·승인·사람 세션으로 만든 자동화의 정기 회차 글. 맡긴 사람(자동화 소유자)이 에이전트 소유자 본인이다.
    let auto_id = automation(&admin, &human, &ch).await;
    let m5 = auto_called(&admin, &ch, &human, &agent, &auto_id, "r5").await;
    let l5 = ok(issue(&w, &agent, &op, &m5, None).await.unwrap());
    let made = lease_mandate(&admin, &l5.lease_id)
        .await
        .expect("automation mandate");
    let (m_auto, m_owner, m_delegator, m_root): (String, String, String, Option<String>) = sqlx::query_as(
        "select automation_id::text, owner_account_id::text, delegator_account_id::text, root_message_id::text from mandate where id = $1::uuid and ended_at is null",
    )
    .bind(&made)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(
        (
            m_auto.as_str(),
            m_owner.as_str(),
            m_delegator.as_str(),
            m_root
        ),
        (auto_id.as_str(), human.as_str(), human.as_str(), None)
    );
    // 다음 회차는 같은 위임장을 잇는다 — 새로 만들지 않고 감사도 한 줄뿐이다.
    let m6 = auto_called(&admin, &ch, &human, &agent, &auto_id, "r6").await;
    let l6 = ok(issue(&w, &agent, &op, &m6, None).await.unwrap());
    assert_eq!(
        lease_mandate(&admin, &l6.lease_id).await.as_deref(),
        Some(made.as_str())
    );
    let audits: Vec<(Option<String>, String)> = sqlx::query_as(
        "select actor_id::text, detail::text from audit_log where action = 'mandate.created' and target = $1",
    )
    .bind(&made)
    .fetch_all(&admin)
    .await
    .unwrap();
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].0.as_deref(), Some(human.as_str()));
    let detail: serde_json::Value = serde_json::from_str(&audits[0].1).unwrap();
    assert_eq!(
        detail,
        serde_json::json!({"mandateId": made, "via": "automation", "automationId": auto_id, "ownerId": human, "delegatorId": human})
    );

    // 맡긴 사람이 지금 이 에이전트를 정할 수 없으면(여기서는 사람이 아닌 계정이 자동화 소유자) 키 없음 — 위임장도 안 생긴다.
    let bot_owner = account(&admin, "tl-auto-bot", "agent").await;
    let auto2 = automation(&admin, &bot_owner, &ch).await;
    let m7 = auto_called(&admin, &ch, &human, &agent, &auto2, "r7").await;
    let l7 = ok(issue(&w, &agent, &op, &m7, None).await.unwrap());
    assert_eq!(lease_mandate(&admin, &l7.lease_id).await, None);
    let n: i64 = sqlx::query_scalar("select count(*) from mandate where automation_id = $1::uuid")
        .bind(&auto2)
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(n, 0);

    // 자동화가 다른 채널 것이면 키 없음.
    let other_ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('tl-rs-other', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let auto3 = automation(&admin, &human, &other_ch).await;
    let m8 = auto_called(&admin, &ch, &human, &agent, &auto3, "r8").await;
    let l8 = ok(issue(&w, &agent, &op, &m8, None).await.unwrap());
    assert_eq!(lease_mandate(&admin, &l8.lease_id).await, None);
    println!("turn-lease rust ok");
}

/// 스레드 `root` 안의 글(작성자 `author`)과, 그 글로 `agent` 를 깨운 깨움 행(`reason`, 1분 전). `meta` 는 글의 meta.
async fn in_thread(
    admin: &PgPool,
    ch: &str,
    root: &str,
    author: &str,
    agent: &str,
    reason: &str,
    meta: serde_json::Value,
) -> String {
    let m: String = sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, 'r', 'user', $4::jsonb) returning id::text",
    )
    .bind(ch)
    .bind(root)
    .bind(author)
    .bind(meta)
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
         values ('human_post', $1::uuid, $2::uuid, $3, nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
    )
    .bind(agent)
    .bind(&m)
    .bind(reason)
    .execute(admin)
    .await
    .unwrap();
    m
}

/// 스레드 머리 글(사람)과 그 머리에서 선 위임장.
async fn thread_with_mandate(admin: &PgPool, ch: &str, human: &str) -> (String, String) {
    let root: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(ch)
    .bind(human)
    .fetch_one(admin)
    .await
    .unwrap();
    let mandate: String = sqlx::query_scalar(
        "insert into mandate(owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
         values ($1::uuid, $1::uuid, $3::uuid, $2::uuid, $3::uuid) returning id::text",
    )
    .bind(human)
    .bind(ch)
    .bind(&root)
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
        .bind(&root)
        .bind(&mandate)
        .execute(admin)
        .await
        .unwrap();
    (root, mandate)
}

/// `agent` 가 맡은 열린 뿌리 작업(목적 글 = `source`).
async fn open_work(admin: &PgPool, ch: &str, root: &str, source: &str, agent: &str) -> String {
    sqlx::query_scalar(
        "with g as (select gen_random_uuid() as id) \
         insert into work(id, channel_id, thread_root_id, root_id, source_message_id, assignee_account_id) \
         select g.id, $1::uuid, $2::uuid, g.id, $3::uuid, $4::uuid from g returning id::text",
    )
    .bind(ch)
    .bind(root)
    .bind(source)
    .bind(agent)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// A2 — 위임 후속 보고·서버 목적 다시 알림으로 깬 턴은 같은 스레드의 목적 글 위임장을 임대에 잇는다(머지 줄·tool 줄은 임대의
/// 위임장으로 찾는다). 다른 스레드 위임장·후속 보고 글 자신이 든 위임장·그림 버튼 누름 줄은 잇지 않는다.
#[tokio::test]
async fn followup_and_loop_wake_inherit_same_thread_mandate() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let human = account(&admin, "a2_human", "human").await;
    let lead = account(&admin, "a2_lead", "agent").await;
    let member = account(&admin, "a2_member", "agent").await;
    let op = operator(&admin, &human, "op-a2").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $3::uuid), ($2::uuid, $3::uuid)",
    )
    .bind(&lead)
    .bind(&member)
    .bind(&human)
    .execute(&admin)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('a2-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();

    // 스레드 T: 사람 머리 글 + 위임장 MT, lead 가 맡은 열린 작업(목적 글 = 머리).
    let (t, mt) = thread_with_mandate(&admin, &ch, &human).await;
    let work_t = open_work(&admin, &ch, &t, &t, &lead).await;

    // ① 위임 후속 보고(member 의 보고 글)로 깬 lead 턴 → MT.
    let fu = in_thread(
        &admin,
        &ch,
        &t,
        &member,
        &lead,
        "delegation_followup",
        serde_json::json!({}),
    )
    .await;
    let l1 = ok(issue(&w, &lead, &op, &fu, None).await.unwrap());
    assert_eq!(
        lease_mandate(&admin, &l1.lease_id).await.as_deref(),
        Some(mt.as_str()),
        "후속 보고"
    );

    // ② 서버 목적 다시 알림(담당 이름의 예약 줄, meta.wake.loop.workId = 그 작업)으로 깬 턴 → MT.
    let loop_meta =
        serde_json::json!({"kind": "wake", "wake": {"loop": {"workId": work_t, "round": 1}}});
    let lw = in_thread(&admin, &ch, &t, &lead, &lead, "wake", loop_meta).await;
    let l2 = ok(issue(&w, &lead, &op, &lw, None).await.unwrap());
    assert_eq!(
        lease_mandate(&admin, &l2.lease_id).await.as_deref(),
        Some(mt.as_str()),
        "목적 다시 알림"
    );

    // 스레드 U: 위임장 MU 가 있지만 lead 의 작업은 없다.
    let (u, mu) = thread_with_mandate(&admin, &ch, &human).await;

    // ③ U 의 후속 보고 → 잇지 않음(U 에 lead 의 작업이 없다 — T 의 위임장도, U 의 위임장도 아니다).
    let fu_u = in_thread(
        &admin,
        &ch,
        &u,
        &member,
        &lead,
        "delegation_followup",
        serde_json::json!({}),
    )
    .await;
    let l3 = ok(issue(&w, &lead, &op, &fu_u, None).await.unwrap());
    assert_eq!(
        lease_mandate(&admin, &l3.lease_id).await,
        None,
        "다른 스레드 후속 보고"
    );

    // ④ U 에 선 목적 다시 알림 줄이 T 의 작업을 가리켜도 잇지 않는다(작업의 스레드 ≠ 줄의 스레드).
    let forged =
        serde_json::json!({"kind": "wake", "wake": {"loop": {"workId": work_t, "round": 1}}});
    let lw_u = in_thread(&admin, &ch, &u, &lead, &lead, "wake", forged).await;
    let l4 = ok(issue(&w, &lead, &op, &lw_u, None).await.unwrap());
    assert_eq!(
        lease_mandate(&admin, &l4.lease_id).await,
        None,
        "다른 스레드 작업을 가리킨 알림"
    );

    // ⑤ 후속 보고 글 자신이 위임장(MU)을 들고 와도 그 값은 잇지 않는다 — 스레드 T 의 목적 글 위임장만.
    let fu_m = in_thread(
        &admin,
        &ch,
        &t,
        &member,
        &lead,
        "delegation_followup",
        serde_json::json!({}),
    )
    .await;
    sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
        .bind(&fu_m)
        .bind(&mu)
        .execute(&admin)
        .await
        .unwrap();
    let l5 = ok(issue(&w, &lead, &op, &fu_m, None).await.unwrap());
    assert_eq!(
        lease_mandate(&admin, &l5.lease_id).await.as_deref(),
        Some(mt.as_str()),
        "보고 글의 위임장"
    );

    // ⑥ loop 표지 없는 보통 예약 줄(agent_wake 위임 없음)은 작업 위임장을 잇지 않는다 — 서버 목적 다시 알림만.
    let plain = in_thread(
        &admin,
        &ch,
        &t,
        &lead,
        &lead,
        "wake",
        serde_json::json!({"kind": "wake", "wake": {}}),
    )
    .await;
    let l6 = ok(issue(&w, &lead, &op, &plain, None).await.unwrap());
    assert_eq!(
        lease_mandate(&admin, &l6.lease_id).await,
        None,
        "보통 예약 줄"
    );

    // ⑦ 작업이 닫히면 잇지 않는다.
    sqlx::query("update work set closed_at = now(), state = 'done' where id = $1::uuid")
        .bind(&work_t)
        .execute(&admin)
        .await
        .unwrap();
    let fu_c = in_thread(
        &admin,
        &ch,
        &t,
        &member,
        &lead,
        "delegation_followup",
        serde_json::json!({}),
    )
    .await;
    let l7 = ok(issue(&w, &lead, &op, &fu_c, None).await.unwrap());
    assert_eq!(lease_mandate(&admin, &l7.lease_id).await, None, "닫힌 작업");
}

/// 글에 적힌 위임장은 맡긴 사람(또는 주인)의 글에서만 잇는다. 에이전트가 쓴 머리 글은 그 에이전트의 소유자가 주인일 때만이다.
#[tokio::test]
async fn a_mandate_is_inherited_only_from_the_delegators_post() {
    use serde_json::json;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let owner = account(&admin, "dp_owner", "human").await;
    let other = account(&admin, "dp_other", "human").await;
    let lead = account(&admin, "dp_lead", "agent").await;
    let late = account(&admin, "dp_late", "agent").await;
    let foreign = account(&admin, "dp_foreign", "agent").await;
    let op = operator(&admin, &owner, "op-dp").await;
    for (a, o) in [(&lead, &owner), (&late, &owner), (&foreign, &other)] {
        sqlx::query(
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(a)
        .bind(o)
        .execute(&admin)
        .await
        .unwrap();
    }
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('dp-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    // `author` 가 쓴 머리 글(부름은 `lead`)과, 그 머리에 선 `owner` 의 위임장(`delegator` 가 맡김).
    let head = |author: &str, delegator: &str| {
        let (admin, ch, lead, owner) = (admin.clone(), ch.clone(), lead.clone(), owner.clone());
        let (author, delegator) = (author.to_owned(), delegator.to_owned());
        async move {
            let root = called(&admin, &ch, &author, &lead, "1 minute").await;
            let id: String = sqlx::query_scalar(
                "insert into mandate(owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
                 values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid) returning id::text",
            )
            .bind(&owner)
            .bind(&delegator)
            .bind(&root)
            .bind(&ch)
            .fetch_one(&admin)
            .await
            .unwrap();
            sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
                .bind(&root)
                .bind(&id)
                .execute(&admin)
                .await
                .unwrap();
            (root, id)
        }
    };
    let got = |agent: &str, cause: &str| {
        let (admin, w, op) = (admin.clone(), w.clone(), op.clone());
        let (agent, cause) = (agent.to_owned(), cause.to_owned());
        async move {
            let l = ok(issue(&w, &agent, &op, &cause, None).await.unwrap());
            lease_mandate(&admin, &l.lease_id).await
        }
    };

    // ① 머리 글을 누가 썼나 × 누가 맡겼나.
    for (name, author, delegator, want) in [
        ("소유자의 머리", &owner, &owner, true),
        ("맡긴 사람의 머리", &other, &other, true),
        ("남의 머리", &other, &owner, false),
        ("소유자의 에이전트가 쓴 머리", &late, &owner, true),
        ("남의 에이전트가 쓴 머리", &foreign, &owner, false),
    ] {
        let (root, id) = head(author, delegator).await;
        assert_eq!(got(&lead, &root).await, want.then_some(id), "{name}");
    }

    // ② 남의 머리 — 어떤 깨움으로 떠도 잇지 않는다.
    let (root, id) = head(&other, &owner).await;
    rewake(&admin, &late, &root, "pending").await;
    assert_eq!(got(&late, &root).await, None, "나중에 불린 에이전트");
    let work = open_work(&admin, &ch, &root, &root, &lead).await;
    let fu = in_thread(
        &admin,
        &ch,
        &root,
        &late,
        &lead,
        "delegation_followup",
        json!({}),
    )
    .await;
    assert_eq!(got(&lead, &fu).await, None, "후속 보고");
    let meta = json!({"kind": "wake", "wake": {"loop": {"workId": work, "round": 1}}});
    let lw = in_thread(&admin, &ch, &root, &lead, &lead, "wake", meta).await;
    assert_eq!(got(&lead, &lw).await, None, "목적 다시 알림");
    // 끝난 위임장도 같다(맨 끝의 되돌림 값).
    sqlx::query("update mandate set ended_at = now(), end_reason = 'owner' where id = $1::uuid")
        .bind(&id)
        .execute(&admin)
        .await
        .unwrap();
    let fu = in_thread(
        &admin,
        &ch,
        &root,
        &late,
        &lead,
        "delegation_followup",
        json!({}),
    )
    .await;
    assert_eq!(got(&lead, &fu).await, None, "끝난 위임장의 후속 보고");

    // ③ 같은 스레드의 답글 — 맡긴 사람과 주인의 글은 잇고, 그 밖의 사람 글은 키가 적혀 있어도 잇지 않는다.
    for (name, author, delegator, want) in [
        ("소유자의 답글", &owner, &owner, true),
        ("맡긴 사람의 답글", &other, &other, true),
        ("남이 맡긴 스레드의 주인 답글", &owner, &other, true),
        ("남의 답글", &other, &owner, false),
    ] {
        let (root, id) = head(&other, delegator).await;
        let m = in_thread(&admin, &ch, &root, author, &lead, "mention", json!({})).await;
        sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
            .bind(&m)
            .bind(&id)
            .execute(&admin)
            .await
            .unwrap();
        assert_eq!(got(&lead, &m).await, want.then_some(id), "{name}");
    }
}

/// 새 위임장의 사정 — 기본은 「끝난 옛 위임장 뒤에 소유자가 카드로 새로 세운, 살아 있는 위임장」이다.
struct Scene {
    ch: String,
    root: String,
    /// 스레드 중간의 사람 글 = 에이전트가 맡은 작업의 목적 글.
    order: String,
    /// 머리 글에서 새로 선 위임장.
    fresh: String,
    work: String,
}

/// 머리 글의 옛 위임장은 끝났고, `delegator` 가 맡긴 새 위임장이 같은 머리에 섰다. 목적 글(`author`)에는 위임장이 적혀 있지 않다.
async fn renewed_thread(
    admin: &PgPool,
    ch: &str,
    owner: &str,
    delegator: &str,
    author: &str,
    agent: &str,
) -> Scene {
    let (root, old) = thread_with_mandate(admin, ch, owner).await;
    let order: String = sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, 'order', 'user') returning id::text",
    )
    .bind(ch)
    .bind(&root)
    .bind(author)
    .fetch_one(admin)
    .await
    .unwrap();
    let work = open_work(admin, ch, &root, &order, agent).await;
    sqlx::query("update mandate set ended_at = now(), end_reason = 'idle' where id = $1::uuid")
        .bind(&old)
        .execute(admin)
        .await
        .unwrap();
    let fresh: String = sqlx::query_scalar(
        "insert into mandate(owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
         values ($1::uuid, $4::uuid, $3::uuid, $2::uuid, $3::uuid) returning id::text",
    )
    .bind(owner)
    .bind(ch)
    .bind(&root)
    .bind(delegator)
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
        .bind(&root)
        .bind(&fresh)
        .execute(admin)
        .await
        .unwrap();
    Scene {
        ch: ch.to_owned(),
        root,
        order,
        fresh,
        work,
    }
}

/// 옛 위임장이 끝난 뒤 스레드 중간에 새 위임장이 섰을 때, 보고·목적 다시 알림으로 깬 턴이 그것을 잇는가 — 목적 글을 쓴 사람이
/// 맡긴, 같은 스레드의, 살아 있는 위임장만. 실제 머지 판정까지 지난다.
#[tokio::test]
async fn followup_wake_inherits_the_mandate_renewed_mid_thread() {
    use harkroom_server::core::merge_checks::decide_with_all_pools;
    use serde_json::json;
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let owner = account(&admin, "rn_owner", "human").await;
    let other = account(&admin, "rn_other", "human").await;
    let lead = account(&admin, "rn_lead", "agent").await;
    let member = account(&admin, "rn_member", "agent").await;
    // 다른 사람이 소유한 에이전트.
    let foreign = account(&admin, "rn_foreign", "agent").await;
    let op = operator(&admin, &owner, "op-rn").await;
    for (a, o) in [(&lead, &owner), (&member, &owner), (&foreign, &other)] {
        sqlx::query(
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(a)
        .bind(o)
        .execute(&admin)
        .await
        .unwrap();
    }
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('rn-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();

    // 보고(member 의 글)로 깬 `agent` 턴의 임대.
    let report = |s: &Scene, agent: &str| {
        let (admin, w, op, member) = (admin.clone(), w.clone(), op.clone(), member.clone());
        let (ch, root, agent) = (s.ch.clone(), s.root.clone(), agent.to_owned());
        async move {
            let m = in_thread(
                &admin,
                &ch,
                &root,
                &member,
                &agent,
                "delegation_followup",
                json!({}),
            )
            .await;
            ok(issue(&w, &agent, &op, &m, None).await.unwrap())
        }
    };
    // 그 임대로 이 PR 을 머지해도 되는가 — 상태 코드와 거절 코드.
    let merge = |lease: &harkroom_server::core::turn_lease::Issued, agent: &str, repo: &str| {
        let (admin, op, agent) = (admin.clone(), op.clone(), agent.to_owned());
        let o = json!({"leaseId": lease.lease_id, "token": lease.token, "repo": repo, "number": 7, "headSha": HEAD});
        async move {
            let r = decide_with_all_pools(&admin, &agent, &op, &o)
                .await
                .unwrap()
                .expect("rust answers");
            let status = r.status().as_u16();
            let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
            let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            (
                status,
                v["error"]["code"].as_str().unwrap_or_default().to_owned(),
            )
        }
    };
    let line = |mandate: &str, agent: &str, until: &'static str| {
        let (admin, mandate, owner, agent) = (
            admin.clone(),
            mandate.to_owned(),
            owner.clone(),
            agent.to_owned(),
        );
        async move {
            sqlx::query(
                "insert into mandate_line(mandate_id, cap, scope, limits, agent_ids, granted_by, via) \
                 values ($1::uuid, 'merge', 'repo:acme/widgets', \
                   jsonb_build_object('until', to_char((now() + $4::interval) at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"')), \
                   array[$3::uuid], $2::uuid, 'button')",
            )
            .bind(&mandate)
            .bind(&owner)
            .bind(&agent)
            .bind(until)
            .execute(&admin)
            .await
            .unwrap();
        }
    };
    let no_line = (403, "no_mandate_line".to_owned());

    // ① 보고로 깬 턴 → 새 위임장을 잇고, 그 줄로 머지가 허락된다. 저장소 판정은 그대로다.
    let s = renewed_thread(&admin, &ch, &owner, &owner, &owner, &lead).await;
    line(&s.fresh, &lead, "7 days").await;
    let l = report(&s, &lead).await;
    assert_eq!(
        lease_mandate(&admin, &l.lease_id).await.as_deref(),
        Some(s.fresh.as_str()),
        "보고"
    );
    assert_eq!(merge(&l, &lead, "acme/widgets").await.0, 200);
    assert_eq!(merge(&l, &lead, "acme/other").await, no_line, "다른 저장소");

    // ② 서버 목적 다시 알림으로 깬 턴도 같다.
    let meta = json!({"kind": "wake", "wake": {"loop": {"workId": s.work, "round": 1}}});
    let lw = in_thread(&admin, &ch, &s.root, &lead, &lead, "wake", meta).await;
    let l = ok(issue(&w, &lead, &op, &lw, None).await.unwrap());
    assert_eq!(
        lease_mandate(&admin, &l.lease_id).await.as_deref(),
        Some(s.fresh.as_str()),
        "목적 다시 알림"
    );

    // ③ 목적 글이 끝난 옛 위임장을 가리켜도 새 위임장을 잇는다.
    let ended: String = sqlx::query_scalar(
        "select id::text from mandate where root_message_id = $1::uuid and ended_at is not null",
    )
    .bind(&s.root)
    .fetch_one(&admin)
    .await
    .unwrap();
    let point = |msg: &str, mandate: &str| {
        let (admin, msg, mandate) = (admin.clone(), msg.to_owned(), mandate.to_owned());
        async move {
            sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
                .bind(&msg)
                .bind(&mandate)
                .execute(&admin)
                .await
                .unwrap();
        }
    };
    point(&s.order, &ended).await;
    let l = report(&s, &lead).await;
    assert_eq!(
        lease_mandate(&admin, &l.lease_id).await.as_deref(),
        Some(s.fresh.as_str()),
        "목적 글의 끝난 위임장"
    );

    // ④ 목적 글에 살아 있는 위임장이 있으면 그것을 쓴다(스레드 위임장으로 바꾸지 않는다).
    let (_, own) = thread_with_mandate(&admin, &ch, &owner).await;
    point(&s.order, &own).await;
    let l = report(&s, &lead).await;
    assert_eq!(
        lease_mandate(&admin, &l.lease_id).await.as_deref(),
        Some(own.as_str()),
        "목적 글의 살아 있는 위임장"
    );

    // ⑤ 줄이 다른 에이전트의 것이거나, 기한이 지났거나, 거둬들였으면 위임장을 이어도 머지는 막힌다.
    let s = renewed_thread(&admin, &ch, &owner, &owner, &owner, &lead).await;
    line(&s.fresh, &member, "7 days").await;
    line(&s.fresh, &lead, "-1 minute").await;
    let l = report(&s, &lead).await;
    assert_eq!(
        merge(&l, &lead, "acme/widgets").await,
        no_line,
        "남의 줄·지난 줄"
    );
    line(&s.fresh, &lead, "7 days").await;
    sqlx::query("update mandate_line set revoked_at = now() where mandate_id = $1::uuid")
        .bind(&s.fresh)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(merge(&l, &lead, "acme/widgets").await, no_line, "거둔 줄");

    // ⑥ 다른 스레드의 위임장은 잇지 않는다 — 이 스레드의 새 위임장이 끝나면 이을 것이 없다(위 스레드들의 것은 살아 있다).
    let s = renewed_thread(&admin, &ch, &owner, &owner, &owner, &lead).await;
    line(&s.fresh, &lead, "7 days").await;
    sqlx::query("update mandate set ended_at = now(), end_reason = 'owner' where id = $1::uuid")
        .bind(&s.fresh)
        .execute(&admin)
        .await
        .unwrap();
    let l = report(&s, &lead).await;
    assert_eq!(
        lease_mandate(&admin, &l.lease_id).await,
        None,
        "끝난 위임장·다른 스레드"
    );
    assert_eq!(merge(&l, &lead, "acme/widgets").await, no_line);

    // ⑦ 7일 동안 쓰지 않은 위임장은 끝낸 표시가 아직 없어도 잇지 않는다.
    let s = renewed_thread(&admin, &ch, &owner, &owner, &owner, &lead).await;
    sqlx::query(
        "update mandate set last_activity_at = now() - interval '7 days 1 minute' where id = $1::uuid",
    )
    .bind(&s.fresh)
    .execute(&admin)
    .await
    .unwrap();
    let l = report(&s, &lead).await;
    assert_eq!(lease_mandate(&admin, &l.lease_id).await, None, "쉰 위임장");

    // ⑧ 다른 사람이 맡긴 위임장 — 목적 글은 소유자가 썼지만 새 위임장은 다른 사람이 맡겼다. 그 반대도 같다.
    let s = renewed_thread(&admin, &ch, &owner, &other, &owner, &lead).await;
    let l = report(&s, &lead).await;
    assert_eq!(
        lease_mandate(&admin, &l.lease_id).await,
        None,
        "남이 맡긴 위임장"
    );
    let s = renewed_thread(&admin, &ch, &owner, &owner, &other, &lead).await;
    let l = report(&s, &lead).await;
    assert_eq!(
        lease_mandate(&admin, &l.lease_id).await,
        None,
        "남이 쓴 목적 글"
    );

    // ⑨ 다른 소유자의 에이전트는 잇지 않는다.
    let s = renewed_thread(&admin, &ch, &owner, &owner, &owner, &foreign).await;
    let l = report(&s, &foreign).await;
    assert_eq!(
        lease_mandate(&admin, &l.lease_id).await,
        None,
        "남의 에이전트"
    );

    // ⑩ 목적 글이 사람 손으로 쓴 글이 아니면(자동화가 사람 이름으로 낸 글) 잇지 않는다.
    let s = renewed_thread(&admin, &ch, &owner, &owner, &owner, &lead).await;
    sqlx::query("update message set meta = '{\"automation\": {}}'::jsonb where id = $1::uuid")
        .bind(&s.order)
        .execute(&admin)
        .await
        .unwrap();
    let l = report(&s, &lead).await;
    assert_eq!(lease_mandate(&admin, &l.lease_id).await, None, "자동화 글");
}

/// V10b — 끊긴 기기의 턴 임대를 다른 오퍼레이터에게 다시 주기. 꺼져 있으면 지금 그대로 거절이고, 켜져 있어도 ㉠ 박동 끊김
/// ㉡ 묻는 오퍼레이터의 살아 있는 잡은 줄 ㉢ 묻는 러너만 스레드 임대를 쥠 — 셋이 모두 참일 때만 준다. 밀려난 임대의 늘리기는
/// 「밀려남」으로 갈린다.
#[tokio::test]
async fn handover_to_another_operator_needs_all_three_signals() {
    use harkroom_server::core::turn_lease::{
        LEASE_HANDOVER_PRIVILEGES, held_elsewhere_now, issue_with, superseded,
    };
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let narrow = PgPool::connect(&write_url).await.unwrap();
    // 넘김 길은 잡은 줄·스레드 임대를 읽는다 — 좁은 쓰기 역할에 그 권한이 없으면(운영에서는 길이 안 열린다) 넓은 풀로 본다.
    let missing = harkroom_server::write::missing_in(&narrow, LEASE_HANDOVER_PRIVILEGES, &[])
        .await
        .unwrap();
    let w = if missing.is_empty() {
        narrow
    } else {
        admin.clone()
    };
    let human = account(&admin, "v10b_human", "human").await;
    let agent = account(&admin, "v10b_agent", "agent").await;
    let op1 = operator(&admin, &human, "op-v10b-1").await;
    let op2 = operator(&admin, &human, "op-v10b-2").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('v10b-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let beat = |id: String, ago: &'static str| {
        let admin = admin.clone();
        async move {
            sqlx::query(
                "update secret_turn_lease set last_renewed_at = now() - $2::interval where id = $1::uuid",
            )
            .bind(&id)
            .bind(ago)
            .execute(&admin)
            .await
            .unwrap();
        }
    };
    let thread_claim = |root: String,
                        holder: &'static str,
                        op: Option<&str>,
                        key: &'static str,
                        secs: i32| {
        let op = op.map(str::to_owned);
        let (admin, agent, ch) = (admin.clone(), agent.clone(), ch.clone());
        async move {
            sqlx::query(
                "insert into agent_thread_claim(agent_id, channel_id, thread_root_id, work_key, holder, expires_at, operator_id) \
                 values ($1::uuid, $2::uuid, $3::uuid, $5, $4, now() + make_interval(secs => $6::int), $7::uuid) \
                 on conflict (agent_id, channel_id, thread_root_id, work_key) do update \
                   set holder = excluded.holder, expires_at = excluded.expires_at, operator_id = excluded.operator_id",
            )
            .bind(&agent)
            .bind(&ch)
            .bind(&root)
            .bind(holder)
            .bind(key)
            .bind(secs)
            .bind(op)
            .execute(&admin)
            .await
            .unwrap();
        }
    };

    let m = called(&admin, &ch, &human, &agent, "1 minute").await;
    let a = ok(issue_with(&w, &agent, &op1, &m, Some("h1"), true)
        .await
        .unwrap());
    beat(a.lease_id.clone(), "6 minutes 1 second").await;
    let ask = |on: bool, holder: Option<&'static str>| {
        let (w, agent, op2, m) = (w.clone(), agent.clone(), op2.clone(), m.clone());
        async move { issue_with(&w, &agent, &op2, &m, holder, on).await.unwrap() }
    };
    // 박동만 끊김 — 잡은 줄도 스레드 임대도 없다.
    assert_eq!(ask(true, Some("h2")).await, Issue::LeaseUsed);
    // ㉢ 만: 묻는 러너가 스레드 임대를 쥠.
    thread_claim(m.clone(), "h2", Some(&op2), "", 90).await;
    assert_eq!(
        ask(true, Some("h2")).await,
        Issue::LeaseUsed,
        "잡은 줄 없음"
    );
    // ㉡ 까지: 묻는 오퍼레이터의 살아 있는 잡은 줄.
    let work = open_work(&admin, &ch, &m, &m, &agent).await;
    sqlx::query(
        "insert into work_claim(work_id, agent_id, operator_id, lease_expires_at) \
         values ($1::uuid, $2::uuid, $3::uuid, now() + interval '90 seconds')",
    )
    .bind(&work)
    .bind(&agent)
    .bind(&op2)
    .execute(&admin)
    .await
    .unwrap();
    // 꺼져 있으면 셋이 다 참이어도 지금 그대로다.
    assert_eq!(
        ask(false, Some("h2")).await,
        Issue::LeaseUsed,
        "스위치 꺼짐"
    );
    // holder 를 밝히지 않은 러너·다른 holder.
    assert_eq!(ask(true, None).await, Issue::LeaseUsed);
    assert_eq!(ask(true, Some("h9")).await, Issue::LeaseUsed);
    // 다른 러너의 스레드 임대가 살아 있으면(작업 열쇠가 달라도) 안 넘긴다.
    thread_claim(m.clone(), "h1", Some(&op1), "other-work", 90).await;
    assert_eq!(
        ask(true, Some("h2")).await,
        Issue::LeaseUsed,
        "옛 러너 살아 있음"
    );
    thread_claim(m.clone(), "h1", Some(&op1), "other-work", -1).await;
    // C1 — holder 글자가 맞아도 그 줄을 다른 오퍼레이터가 잡았거나(옛 러너의 줄) 누가 잡았는지 모르면 안 넘긴다.
    for op in [Some(op1.as_str()), None] {
        thread_claim(m.clone(), "h2", op, "", 90).await;
        assert_eq!(
            ask(true, Some("h2")).await,
            Issue::LeaseUsed,
            "줄의 오퍼레이터가 묻는 쪽이 아님: {op:?}"
        );
    }
    // 같은 holder 글자의 다른 줄이 남의 것이어도 「묻는 러너만」이 아니다.
    thread_claim(m.clone(), "h2", Some(&op2), "", 90).await;
    thread_claim(m.clone(), "h2", Some(&op1), "other-work", 90).await;
    assert_eq!(ask(true, Some("h2")).await, Issue::LeaseUsed);
    thread_claim(m.clone(), "h2", Some(&op1), "other-work", -1).await;
    // 박동이 신선하면 안 넘긴다.
    beat(a.lease_id.clone(), "5 minutes 50 seconds").await;
    assert_eq!(ask(true, Some("h2")).await, Issue::LeaseUsed, "박동 신선");
    // V10c — 그때만 「다른 기기가 지금 돌린다」. 자기 오퍼레이터에게는 아니다.
    assert!(held_elsewhere_now(&w, &agent, &op2, &m).await.unwrap());
    assert!(!held_elsewhere_now(&w, &agent, &op1, &m).await.unwrap());
    beat(a.lease_id.clone(), "6 minutes 1 second").await;
    assert!(
        !held_elsewhere_now(&w, &agent, &op2, &m).await.unwrap(),
        "박동이 끊기면 아니다"
    );
    // 잡은 줄이 만료됐으면 안 넘긴다.
    sqlx::query("update work_claim set lease_expires_at = now() - interval '1 second' where work_id = $1::uuid")
        .bind(&work)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        ask(true, Some("h2")).await,
        Issue::LeaseUsed,
        "잡은 줄 만료"
    );
    sqlx::query("update work_claim set lease_expires_at = now() + interval '90 seconds' where work_id = $1::uuid")
        .bind(&work)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(live(&admin, &agent, &m).await, 1);

    // 셋 모두 참 — 넘긴다. 앞 임대는 같은 tx 에서 끝나고 새 임대가 그것을 가리킨다.
    let b = ok(ask(true, Some("h2")).await);
    let r = b.reissue.clone().expect("reissue");
    assert_eq!(r.old_lease_id, a.lease_id);
    assert_eq!(r.via, "device_handover");
    let (old_ended, link, new_op): (bool, Option<String>, String) = sqlx::query_as(
        "select (select ended_at is not null from secret_turn_lease where id = $1::uuid), \
                (select reissue_of::text from secret_turn_lease where id = $2::uuid), \
                (select operator_id::text from secret_turn_lease where id = $2::uuid)",
    )
    .bind(&a.lease_id)
    .bind(&b.lease_id)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(old_ended);
    assert_eq!(link.as_deref(), Some(a.lease_id.as_str()));
    assert_eq!(new_op, op2);
    assert_eq!(live(&admin, &agent, &m).await, 1);

    // V10c — 넘긴 뒤에는 옛 기기 쪽에서 보면 새 기기가 돌리는 중이다(끝나면 아니다).
    assert!(held_elsewhere_now(&w, &agent, &op1, &m).await.unwrap());

    // 옛 기기의 늘리기는 빈손이고 「밀려남」으로 갈린다 — 자기 토큰·자기 오퍼레이터일 때만.
    assert_eq!(
        renew(&w, &a.lease_id, &a.token, &agent, &op1)
            .await
            .unwrap(),
        None
    );
    assert!(
        superseded(&w, &a.lease_id, &a.token, &agent, &op1)
            .await
            .unwrap()
    );
    assert!(
        !superseded(&w, &a.lease_id, "wrong-token", &agent, &op1)
            .await
            .unwrap()
    );
    assert!(
        !superseded(&w, &a.lease_id, &a.token, &agent, &op2)
            .await
            .unwrap()
    );
    assert!(
        !superseded(&w, &b.lease_id, &b.token, &agent, &op2)
            .await
            .unwrap()
    );

    // 같은 기기 다시 주기는 켜져 있어도 그대로이고 「밀려남」이 아니다.
    let m2 = called(&admin, &ch, &human, &agent, "1 minute").await;
    let c = ok(issue_with(&w, &agent, &op1, &m2, None, true).await.unwrap());
    beat(c.lease_id.clone(), "6 minutes 1 second").await;
    let d = ok(issue_with(&w, &agent, &op1, &m2, None, true).await.unwrap());
    assert_eq!(d.reissue.as_ref().map(|r| r.via), Some("stale_beat"));
    assert!(
        !superseded(&w, &c.lease_id, &c.token, &agent, &op1)
            .await
            .unwrap()
    );
}

/// C3 — 잡은 줄 문지기(`HARKROOM_CLAIM_BASIS=enforce`). 문지기가 없으면 지금 그대로 나가고, 있으면 **거절을 더하기만** 한다:
/// 다른 기기가 그 스레드의 줄을 쥐고 있으면 임대를 만들지 않고, 이 기기가 쥐었으면 나간다. 부름이 없는 물음은 문지기와 무관하게 거절이다.
#[tokio::test]
async fn claim_gate_refuses_without_the_line_and_never_opens() {
    use harkroom_server::core::claim_basis::{CLAIM_BASIS_PRIVILEGES, Gate, Rules, parse_rules};
    use harkroom_server::core::turn_lease::issue_gated;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let narrow = PgPool::connect(&write_url).await.unwrap();
    // 문지기는 잡은 줄·작업 행을 읽는다 — 좁은 쓰기 역할에 그 권한이나 발급 권한이 없으면 넓은 풀로 본다.
    let mut missing = harkroom_server::write::missing_in(&narrow, CLAIM_BASIS_PRIVILEGES, &[])
        .await
        .unwrap();
    missing.extend(
        harkroom_server::write::missing_in(&narrow, TURN_LEASE_PRIVILEGES, &[])
            .await
            .unwrap(),
    );
    let w = if missing.is_empty() {
        narrow
    } else {
        admin.clone()
    };
    let human = account(&admin, "c3_human", "human").await;
    let agent = account(&admin, "c3_agent", "agent").await;
    let op1 = operator(&admin, &human, "op-c3-1").await;
    let op2 = operator(&admin, &human, "op-c3-2").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('c3-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let claim = |work: String, op: String, secs: i32| {
        let (admin, agent) = (admin.clone(), agent.clone());
        async move {
            sqlx::query(
                "insert into work_claim(work_id, agent_id, operator_id, lease_expires_at) \
                 values ($1::uuid, $2::uuid, $3::uuid, now() + make_interval(secs => $4::int)) \
                 on conflict (work_id) do update set operator_id = excluded.operator_id, \
                   lease_expires_at = excluded.lease_expires_at, released_at = null, release_reason = null",
            )
            .bind(&work)
            .bind(&agent)
            .bind(&op)
            .bind(secs)
            .execute(&admin)
            .await
            .unwrap();
        }
    };
    let gate = |rules: Rules, pool: Option<bool>| {
        Some(Gate {
            rules,
            pool,
            trial: false,
        })
    };
    let strict = parse_rules(Some("other_live,not_held,no_work"), Some("0"));

    // ① 다른 기기(op1)가 줄을 쥐었다 — op2 의 물음은 거절되고 임대 행이 생기지 않는다. 문지기가 없으면 지금 그대로 나간다.
    let m1 = called(&admin, &ch, &human, &agent, "1 minute").await;
    let w1 = open_work(&admin, &ch, &m1, &m1, &agent).await;
    claim(w1.clone(), op1.clone(), 90).await;
    let r = issue_gated(
        &w,
        &agent,
        &op2,
        &m1,
        None,
        false,
        gate(Rules::DEFAULT, None),
    )
    .await
    .unwrap();
    match r {
        Issue::NoClaim { refused, .. } => {
            assert_eq!(refused.reason, "other_live");
            assert!(refused.other_live);
        }
        other => panic!("기대: 거절, 받음: {other:?}"),
    }
    assert_eq!(
        live(&admin, &agent, &m1).await,
        0,
        "거절은 임대를 남기지 않는다"
    );
    // 쥔 기기는 같은 문지기를 지나 임대를 받는다.
    ok(
        issue_gated(&w, &agent, &op1, &m1, None, false, gate(strict, Some(true)))
            .await
            .unwrap(),
    );
    assert_eq!(live(&admin, &agent, &m1).await, 1);
    // 임대가 나간 뒤 다른 기기의 물음은 문지기 앞의 판정(이미 준 부름)에서 거절된다 — 문지기는 그 판정을 바꾸지 않는다.
    assert_eq!(
        issue_gated(&w, &agent, &op2, &m1, None, false, None)
            .await
            .unwrap(),
        Issue::LeaseUsed
    );

    // ①b 거절은 아무것도 남기지 않는다 — 쥔 기기가 줄을 놓으면 같은 물음이 그대로 나간다(부름이 묻히지 않는다).
    let m1b = called(&admin, &ch, &human, &agent, "1 minute").await;
    let w1b = open_work(&admin, &ch, &m1b, &m1b, &agent).await;
    claim(w1b.clone(), op1.clone(), 90).await;
    for _ in 0..2 {
        let r = issue_gated(
            &w,
            &agent,
            &op2,
            &m1b,
            None,
            false,
            gate(Rules::DEFAULT, Some(false)),
        )
        .await
        .unwrap();
        assert!(
            matches!(&r, Issue::NoClaim { refused, .. } if refused.reason == "other_live" && refused.pool == Some(false)),
            "{r:?}"
        );
    }
    assert_eq!(live(&admin, &agent, &m1b).await, 0);
    sqlx::query(
        "update work_claim set released_at = now(), release_reason = 'released' where work_id = $1::uuid",
    )
    .bind(&w1b)
    .execute(&admin)
    .await
    .unwrap();
    ok(issue_gated(
        &w,
        &agent,
        &op2,
        &m1b,
        None,
        false,
        gate(Rules::DEFAULT, Some(false)),
    )
    .await
    .unwrap());
    assert_eq!(live(&admin, &agent, &m1b).await, 1);

    // ② 아무도 안 쥠 — 기본 규칙은 막지 않고, `not_held` 를 켠 규칙은 풀로 알린 기기만 막는다.
    let m2 = called(&admin, &ch, &human, &agent, "1 minute").await;
    let w2 = open_work(&admin, &ch, &m2, &m2, &agent).await;
    let r = issue_gated(&w, &agent, &op1, &m2, None, false, gate(strict, Some(true)))
        .await
        .unwrap();
    assert!(
        matches!(&r, Issue::NoClaim { refused, .. } if refused.reason == "not_held" && !refused.other_live),
        "{r:?}"
    );
    assert_eq!(live(&admin, &agent, &m2).await, 0);
    // 막 만료된 이 기기의 줄은 여유 안이면 쥔 것으로 본다(여유 0 이면 아니다).
    claim(w2.clone(), op1.clone(), -5).await;
    let r = issue_gated(&w, &agent, &op1, &m2, None, false, gate(strict, Some(true)))
        .await
        .unwrap();
    assert!(matches!(r, Issue::NoClaim { .. }), "여유 0");
    let lenient = parse_rules(Some("other_live,not_held,no_work"), Some("30"));
    ok(issue_gated(
        &w,
        &agent,
        &op1,
        &m2,
        None,
        false,
        gate(lenient, Some(true)),
    )
    .await
    .unwrap());

    // ③ 열린 작업 행이 없다 — 풀 표지가 없거나 모르면 막지 않는다. 기본 규칙도 막지 않는다.
    let m3 = called(&admin, &ch, &human, &agent, "1 minute").await;
    let r = issue_gated(&w, &agent, &op1, &m3, None, false, gate(strict, Some(true)))
        .await
        .unwrap();
    assert!(
        matches!(&r, Issue::NoClaim { refused, .. } if refused.reason == "no_work"),
        "{r:?}"
    );
    ok(
        issue_gated(&w, &agent, &op1, &m3, None, false, gate(strict, None))
            .await
            .unwrap(),
    );
    let m4 = called(&admin, &ch, &human, &agent, "1 minute").await;
    ok(issue_gated(
        &w,
        &agent,
        &op1,
        &m4,
        None,
        false,
        gate(Rules::DEFAULT, Some(true)),
    )
    .await
    .unwrap());

    // ④ 줄은 권한의 근거가 아니다 — 부름이 없는 글은 줄을 쥐고 있어도 문지기와 무관하게 거절이다.
    let stranger: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'hi', 'user') returning id::text",
    )
    .bind(&ch)
    .bind(&human)
    .fetch_one(&admin)
    .await
    .unwrap();
    let w5 = open_work(&admin, &ch, &stranger, &stranger, &agent).await;
    claim(w5, op1.clone(), 90).await;
    assert_eq!(
        issue_gated(
            &w,
            &agent,
            &op1,
            &stranger,
            None,
            false,
            gate(strict, Some(true))
        )
        .await
        .unwrap(),
        Issue::NotInvoked
    );
}

/// 이어진 모델 거절 횟수 — 임대가 없는 오래된 부름에서도 세고, 다른 실패가 끼면 0 으로, 새 깨움 행은 0 부터다. 남의 부름·닫힌 부름은
/// 고치지 않는다.
#[tokio::test]
async fn model_rejects_are_counted_on_the_open_wake() {
    use harkroom_server::core::turn_lease::note_model_reject;
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let human = account(&admin, "mr_human", "human").await;
    let agent = account(&admin, "mr_agent", "agent").await;
    let other = account(&admin, "mr_other", "agent").await;
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('mr-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let m = called(&admin, &ch, &human, &agent, "30 hours").await;
    let note = |who: String, m: String, rejected: bool| {
        let w = w.clone();
        async move { note_model_reject(&w, &who, &m, rejected).await.unwrap() }
    };
    assert_eq!(note(agent.clone(), m.clone(), true).await, 1);
    assert_eq!(note(agent.clone(), m.clone(), true).await, 2);
    assert_eq!(
        note(other.clone(), m.clone(), true).await,
        0,
        "남의 부름은 세지 않는다"
    );
    assert_eq!(note(agent.clone(), m.clone(), true).await, 3);
    assert_eq!(note(agent.clone(), m.clone(), false).await, 0, "끊겼다");
    assert_eq!(note(agent.clone(), m.clone(), true).await, 1);

    // 닫힌 행은 고치지 않고, 같은 글로 다시 깨운 행은 0 부터 센다.
    sqlx::query("update wake set state = 'done', closed_at = now() where message_id = $1::uuid")
        .bind(&m)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(note(agent.clone(), m.clone(), true).await, 0);
    rewake(&admin, &agent, &m, "pending").await;
    assert_eq!(note(agent.clone(), m.clone(), true).await, 1);
}
