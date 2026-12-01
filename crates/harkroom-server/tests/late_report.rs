//! N4-6 — 닫힌 위임에 늦게 온 결과 글(`message.report`)이 위임자에게 가는 update 길에 실리는지 실제 스키마에서 본다
//! (`core/late_report.rs` + 기한 스윕의 `flush_updates`). `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//! 스위치 꺼짐·글자 판정은 단위 시험이 본다(env 는 프로세스에서 한 번만 읽힌다).
//! N4-7 — 사람에게 쓴 보고(오판 꼴)는 싣지 않고, 위임자를 짚은 보고(맞는 꼴)는 싣는다 · 창은 위임자가 닫은 때부터.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::{answer, answer_report};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::loops::delegation_deadline::sweep;
use serde_json::json;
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
    a
}

/// 새 스레드 머리.
async fn thread(pool: &PgPool, channel: &str, by: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(channel)
    .bind(by)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 위임 하나(위임 글 + 의무 한 줄)를 주어진 결말로 세운다. `closed_ago` 초 전에 닫혔고 `created_ago` 초 전에 만들어졌다.
#[allow(clippy::too_many_arguments)]
async fn deleg(
    pool: &PgPool,
    channel: &str,
    root: &str,
    lead: &str,
    mate: &str,
    outcome: Option<&str>,
    reason: Option<&str>,
    closed_ago: i32,
    created_ago: i32,
) -> String {
    let msg: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, $3::uuid, '해 줘', 'user', $4::jsonb) returning id::text",
    )
    .bind(channel)
    .bind(lead)
    .bind(root)
    .bind(json!({ "kind": "delegation", "delegation": { "open": [] } }).to_string())
    .fetch_one(pool)
    .await
    .unwrap();
    let d: String = sqlx::query_scalar(
        "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, created_at, notified_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', now() - make_interval(secs => $5), \
                 case when $6::bool then now() end) returning id::text",
    )
    .bind(&msg)
    .bind(lead)
    .bind(channel)
    .bind(root)
    .bind(created_ago)
    .bind(outcome.is_some())
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into team_delegation_item(delegation_id, delegate_account_id, outcome, closed_reason, closed_at) \
         values ($1::uuid, $2::uuid, $3, $4, case when $3::text is not null then now() - make_interval(secs => $5) end)",
    )
    .bind(&d)
    .bind(mate)
    .bind(outcome)
    .bind(reason)
    .bind(closed_ago)
    .execute(pool)
    .await
    .unwrap();
    d
}

/// 그 위임의 위임 글 id.
async fn deleg_msg(pool: &PgPool, d: &str) -> String {
    sqlx::query_scalar("select message_id::text from team_delegation where id = $1::uuid")
        .bind(d)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// (결말, 대기 중 update 글 id, 나간 update 수).
async fn item(pool: &PgPool, d: &str) -> (Option<String>, Option<String>, i32) {
    sqlx::query_as(
        "select outcome, update_pending_message_id::text, update_count from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(d)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 위임자의 그 스레드 inbox — (글 id, 까닭) 을 글 순서로.
async fn inbox(pool: &PgPool, who: &str, root: &str) -> Vec<(String, String)> {
    sqlx::query_as(
        "select x.message_id::text, x.reason from inbox x join message m on m.id = x.message_id \
          where x.account_id = $1::uuid and m.thread_root_id = $2::uuid order by m.seq",
    )
    .bind(who)
    .bind(root)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn last_by(pool: &PgPool, root: &str, author: &str) -> String {
    sqlx::query_scalar(
        "select id::text from message where thread_root_id = $1::uuid and author_id = $2::uuid order by seq desc limit 1",
    )
    .bind(root)
    .bind(author)
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn late_report_on_a_closed_delegation_reaches_the_delegator_once() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 이것 하나다.
    unsafe {
        std::env::set_var("HARKROOM_DELEGATION_V2", "on");
        std::env::set_var("HARKROOM_DELEGATION_IMPLICIT", "off");
        std::env::set_var("HARKROOM_LATE_REPORT_NOTIFY", "on");
    }
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let alice = mk(&pool, "lr-alice", "human").await;
    let lead = agent(&pool, "lr-lead", &alice).await;
    let mate = agent(&pool, "lr-mate", &alice).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('lr-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let report = |root: &str| {
        let args = json!({ "channelId": channel, "threadRootId": root, "body": "하나 더 확인했다", "checks": ["봤다"] });
        let (st, mate, pool, root) = (&st, mate.clone(), &pool, root.to_owned());
        async move {
            let out = answer_report(st, &mate, &args, None, None, false)
                .await
                .expect("reported");
            assert!(!out.contains("\"isError\":true"), "{out}");
            last_by(pool, &root, &mate.id).await
        }
    };
    // 대기 중 update 를 「조용한 60초」가 지난 것으로 만들고 스윕을 돈다.
    let flush = || {
        let pool = &pool;
        async move {
            sqlx::query(
                "update team_delegation_item set update_pending_at = now() - interval '61 seconds' \
                  where update_pending_message_id is not null",
            )
            .execute(pool)
            .await
            .unwrap();
            sweep(pool, true).await.unwrap();
        }
    };
    let ch = channel.as_str();
    let (l, m) = (lead.id.as_str(), mate.id.as_str());

    // ① 위임자가 56초 전에 닫은 위임 — 늦은 보고가 그 의무에 실리고, 스윕이 위임자 inbox 로 한 번 넘긴다.
    let r1 = thread(&pool, ch, &alice.id).await;
    let d1 = deleg(
        &pool,
        ch,
        &r1,
        l,
        m,
        Some("closed"),
        Some("delegator_close"),
        56,
        120,
    )
    .await;
    let m1 = report(&r1).await;
    assert_eq!(
        item(&pool, &d1).await,
        (Some("closed".into()), Some(m1.clone()), 0)
    );
    assert!(
        inbox(&pool, l, &r1).await.is_empty(),
        "스윕 전에는 아직 없다"
    );
    flush().await;
    assert_eq!(
        inbox(&pool, l, &r1).await,
        vec![(m1.clone(), "delegation_update".into())]
    );
    assert_eq!(
        item(&pool, &d1).await,
        (Some("closed".into()), None, 1),
        "닫힌 채로다"
    );
    // 다시 쓸어도 더 깨우지 않는다.
    flush().await;
    assert_eq!(inbox(&pool, l, &r1).await.len(), 1);
    // 늦은 보고가 또 오면 안 읽은 update 는 새 것 하나로 갈음된다(쌓이지 않는다).
    let m1b = report(&r1).await;
    flush().await;
    assert_eq!(
        inbox(&pool, l, &r1).await,
        vec![(m1b, "delegation_update".into())]
    );
    assert_eq!(item(&pool, &d1).await.2, 2);

    // ② 닫힌 지 7시간 — 창(6시간) 밖이라 싣지 않는다.
    let r2 = thread(&pool, ch, &alice.id).await;
    let d2 = deleg(
        &pool,
        ch,
        &r2,
        l,
        m,
        Some("closed"),
        Some("delegator_close"),
        7 * 3600,
        8 * 3600,
    )
    .await;
    report(&r2).await;
    assert_eq!(item(&pool, &d2).await.1, None);

    // ③ 사람이 멈춘 것(`canceled`)·오래돼 자동으로 닫힌 것(`idle`)은 싣지 않는다.
    for (outcome, reason) in [
        ("canceled", None),
        ("closed", Some("idle")),
        ("closed", Some("max_age")),
    ] {
        let r = thread(&pool, ch, &alice.id).await;
        let d = deleg(&pool, ch, &r, l, m, Some(outcome), reason, 10, 60).await;
        report(&r).await;
        assert_eq!(item(&pool, &d).await.1, None, "{outcome} {reason:?}");
        flush().await;
        assert!(inbox(&pool, l, &r).await.is_empty(), "{outcome} {reason:?}");
    }

    // ④ 실패로 닫힌 뒤의 보고는 싣는다.
    let r4 = thread(&pool, ch, &alice.id).await;
    let d4 = deleg(&pool, ch, &r4, l, m, Some("failed"), None, 10, 60).await;
    let m4 = report(&r4).await;
    assert_eq!(item(&pool, &d4).await.1, Some(m4));

    // ⑤ 결과 글이 아닌 보통 글은 닫힌 위임을 건드리지 않는다.
    let r5 = thread(&pool, ch, &alice.id).await;
    let d5 = deleg(
        &pool,
        ch,
        &r5,
        l,
        m,
        Some("closed"),
        Some("delegator_close"),
        10,
        60,
    )
    .await;
    let args = json!({ "channelId": channel, "threadRootId": r5, "body": "참고로 적어 둔다" });
    answer(&st, &mate, &args, None, None, false)
        .await
        .expect("posted");
    assert_eq!(item(&pool, &d5).await.1, None);

    // ⑥ 더 최근의 열린 위임이 있으면 보고는 그것을 닫고(옛 길 — `delegation_done` 한 번), 앞서 닫힌 위임은 그대로다.
    let r6 = thread(&pool, ch, &alice.id).await;
    let old6 = deleg(
        &pool,
        ch,
        &r6,
        l,
        m,
        Some("closed"),
        Some("delegator_close"),
        10,
        120,
    )
    .await;
    let new6 = deleg(&pool, ch, &r6, l, m, None, None, 0, 60).await;
    report(&r6).await;
    assert_eq!(item(&pool, &new6).await.0.as_deref(), Some("reported"));
    assert_eq!(item(&pool, &old6).await.1, None);
    flush().await;
    let got: Vec<String> = inbox(&pool, l, &r6)
        .await
        .into_iter()
        .map(|x| x.1)
        .collect();
    assert_eq!(got, vec!["delegation_done".to_string()]);

    // ⑦ 가장 최근 위임이 보고됨(`reported`)이면 옛 update 길이 그 의무에 싣는다 — 더 앞의 닫힌 위임에는 싣지 않는다.
    let r7 = thread(&pool, ch, &alice.id).await;
    let old7 = deleg(
        &pool,
        ch,
        &r7,
        l,
        m,
        Some("closed"),
        Some("delegator_close"),
        10,
        120,
    )
    .await;
    let new7 = deleg(&pool, ch, &r7, l, m, Some("reported"), None, 5, 60).await;
    let m7 = report(&r7).await;
    assert_eq!(item(&pool, &new7).await.1, Some(m7.clone()));
    assert_eq!(item(&pool, &old7).await.1, None);
    flush().await;
    assert_eq!(
        inbox(&pool, l, &r7).await,
        vec![(m7, "delegation_update".into())]
    );

    // ⑧ 자기 조각(넘긴 쪽 = 담당)은 고르지 않는다 — 자기 자신을 깨우지 않는다.
    let r8 = thread(&pool, ch, &alice.id).await;
    let d8 = deleg(
        &pool,
        ch,
        &r8,
        m,
        m,
        Some("closed"),
        Some("delegator_close"),
        10,
        60,
    )
    .await;
    report(&r8).await;
    assert_eq!(item(&pool, &d8).await.1, None);

    // ⑨ 담당이 아닌 에이전트의 보고는 남의 닫힌 위임을 건드리지 않는다.
    let r9 = thread(&pool, ch, &alice.id).await;
    let d9 = deleg(
        &pool,
        ch,
        &r9,
        l,
        m,
        Some("closed"),
        Some("delegator_close"),
        10,
        60,
    )
    .await;
    let other = agent(&pool, "lr-other", &alice).await;
    let args =
        json!({ "channelId": channel, "threadRootId": r9, "body": "지나가다", "checks": ["x"] });
    answer_report(&st, &other, &args, None, None, false)
        .await
        .expect("reported");
    assert_eq!(item(&pool, &d9).await.1, None);

    // 본문을 골라 쓰는 보고 — 멘션 꼴을 본다(N4-7).
    let report_with = |root: &str, body: &str| {
        let args =
            json!({ "channelId": channel, "threadRootId": root, "body": body, "checks": ["봤다"] });
        let (st, mate, pool, root) = (&st, mate.clone(), &pool, root.to_owned());
        async move {
            let out = answer_report(st, &mate, &args, None, None, false)
                .await
                .expect("reported");
            assert!(!out.contains("\"isError\":true"), "{out}");
            last_by(pool, &root, &mate.id).await
        }
    };

    // ⑩ 오판 꼴 — 사람이 맡긴 일(위임 행 없음)을 끝내고 **그 사람에게** 쓴 보고는 같은 스레드의 남의 옛 위임에 싣지 않는다.
    let r10 = thread(&pool, ch, &alice.id).await;
    let d10 = deleg(
        &pool,
        ch,
        &r10,
        l,
        m,
        Some("closed"),
        Some("delegator_close"),
        94 * 60,
        100 * 60,
    )
    .await;
    report_with(&r10, "@lr-alice 판올림이 끝났습니다").await;
    assert_eq!(item(&pool, &d10).await.1, None, "사람에게 쓴 글");
    flush().await;
    assert!(
        inbox(&pool, l, &r10)
            .await
            .iter()
            .all(|x| x.1 != "delegation_update"),
        "옛 위임자는 깨어나지 않는다"
    );
    // 본문 가운데에서 사람을 불러도 같다(사람 멘션은 어디에 있든 부름이다).
    report_with(&r10, "끝났습니다. 확인은 @lr-alice 가 한다").await;
    assert_eq!(item(&pool, &d10).await.1, None);

    // ⑪ 맞는 꼴 — 위임자를 짚은 늦은 보고는 싣는다. 사람을 함께 불러도 위임자를 짚었으면 싣는다.
    for body in [
        "@lr-lead CI 초록, 머지됐다",
        "@lr-lead 끝났다. @lr-alice 할 일: 없음",
    ] {
        let r = thread(&pool, ch, &alice.id).await;
        let d = deleg(
            &pool,
            ch,
            &r,
            l,
            m,
            Some("closed"),
            Some("delegator_close"),
            270,
            600,
        )
        .await;
        let got = report_with(&r, body).await;
        assert_eq!(item(&pool, &d).await.1, Some(got), "{body}");
    }
    // 다른 에이전트만 짚은 글은 사람에게 쓴 글이 아니다 — 예전대로 싣는다.
    let r11 = thread(&pool, ch, &alice.id).await;
    let d11 = deleg(
        &pool,
        ch,
        &r11,
        l,
        m,
        Some("closed"),
        Some("delegator_close"),
        25,
        600,
    )
    .await;
    let m11 = report_with(&r11, "lr-other 가 본 것까지 확인했다 — 참고: @lr-other").await;
    assert_eq!(item(&pool, &d11).await.1, Some(m11));

    // ⑫ 창은 위임자가 닫은 때부터다 — 7시간 전에 보고된 의무를 위임자가 방금 닫았으면 그 뒤의 보고는 창 안이다.
    let r12 = thread(&pool, ch, &alice.id).await;
    let d12 = deleg(
        &pool,
        ch,
        &r12,
        l,
        m,
        Some("reported"),
        None,
        7 * 3600,
        8 * 3600,
    )
    .await;
    let closed: Vec<String> =
        sqlx::query_scalar(harkroom_server::core::mcp::writes::CLOSE_ITEMS_SQL)
            .bind(l)
            .bind(&r12)
            .bind(None::<String>)
            .bind(None::<String>)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(closed, vec![d12.clone()]);
    let age: i64 = sqlx::query_scalar(
        "select extract(epoch from (now() - closed_at))::bigint from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(&d12)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(age < 60, "closed_at 은 위임자가 닫은 때다: {age}");
    let m12 = report(&r12).await;
    assert_eq!(item(&pool, &d12).await.1, Some(m12));

    // N4-7b — 위임자가 둘인 스레드. 보고는 **그 일을 넘긴 위임자**의 위임에만 붙는다(가장 최근 위임이 남의 것이어도).
    let lead2 = agent(&pool, "lr-lead2", &alice).await;
    let l2 = lead2.id.as_str();
    // 이 턴을 깨운 글(`cause`)을 골라 쓰는 보고 — 오퍼레이터를 거친 요청의 원인 헤더다.
    let report_woken = |root: &str, cause: &str, body: &str| {
        let args =
            json!({ "channelId": channel, "threadRootId": root, "body": body, "checks": ["봤다"] });
        let (st, mate, pool, root, cause) =
            (&st, mate.clone(), &pool, root.to_owned(), cause.to_owned());
        async move {
            let out = answer_report(st, &mate, &args, Some(&cause), None, true)
                .await
                .expect("reported");
            assert!(!out.contains("\"isError\":true"), "{out}");
            last_by(pool, &root, &mate.id).await
        }
    };
    let closed = (Some("closed"), Some("delegator_close"));
    let superseded = (Some("closed"), Some("superseded"));

    // ⑬ 위임자 A 의 위임 글로 깬 턴의 늦은 보고 — 더 최근에 닫힌 B 의 위임이 아니라 A 의 위임에 붙고, B 는 깨어나지 않는다.
    let r13 = thread(&pool, ch, &alice.id).await;
    let a13 = deleg(&pool, ch, &r13, l, m, closed.0, closed.1, 1800, 3600).await;
    let b13 = deleg(&pool, ch, &r13, l2, m, closed.0, closed.1, 600, 1200).await;
    let m13 = report_woken(&r13, &deleg_msg(&pool, &a13).await, "하나 더 확인했다").await;
    assert_eq!(item(&pool, &b13).await.1, None, "남의 위임에는 붙지 않는다");
    assert_eq!(item(&pool, &a13).await.1, Some(m13.clone()));
    flush().await;
    assert_eq!(
        inbox(&pool, l, &r13).await,
        vec![(m13, "delegation_update".into())]
    );
    assert!(
        inbox(&pool, l2, &r13).await.is_empty(),
        "다른 위임자는 깨어나지 않는다"
    );

    // ⑭ 대체된(`superseded`) A 의 위임 글로 깬 턴 — A 에게 실을 위임이 없으면 **아무 데도 싣지 않는다**(B 의 최근 위임으로 흘리지 않는다).
    let r14 = thread(&pool, ch, &alice.id).await;
    let a14 = deleg(
        &pool,
        ch,
        &r14,
        l,
        m,
        superseded.0,
        superseded.1,
        1200,
        3600,
    )
    .await;
    let b14 = deleg(&pool, ch, &r14, l2, m, closed.0, closed.1, 600, 900).await;
    report_woken(&r14, &deleg_msg(&pool, &a14).await, "하나 더 확인했다").await;
    assert_eq!(item(&pool, &b14).await.1, None, "남의 위임에는 붙지 않는다");
    assert_eq!(item(&pool, &a14).await.1, None, "대체된 의무는 싣지 않는다");
    flush().await;
    assert!(inbox(&pool, l2, &r14).await.is_empty());
    assert!(inbox(&pool, l, &r14).await.is_empty());

    // ⑮ 같은 위임자의 대체는 승계다 — A 의 옛(대체된) 위임 글로 깬 턴의 보고는 A 의 가장 최근 위임에 실린다. B 는 그대로다.
    let r15 = thread(&pool, ch, &alice.id).await;
    let old15 = deleg(
        &pool,
        ch,
        &r15,
        l,
        m,
        superseded.0,
        superseded.1,
        1200,
        3600,
    )
    .await;
    let b15 = deleg(&pool, ch, &r15, l2, m, closed.0, closed.1, 900, 1500).await;
    let new15 = deleg(&pool, ch, &r15, l, m, closed.0, closed.1, 600, 1200).await;
    let m15 = report_woken(&r15, &deleg_msg(&pool, &old15).await, "하나 더 확인했다").await;
    assert_eq!(item(&pool, &new15).await.1, Some(m15));
    assert_eq!(item(&pool, &old15).await.1, None);
    assert_eq!(item(&pool, &b15).await.1, None);

    // ⑯ 깨운 글을 모르고(예약으로 깬 턴 등) 창 안에 위임자가 둘이면 고를 근거가 없다 — 싣지 않는다.
    let r16 = thread(&pool, ch, &alice.id).await;
    let a16 = deleg(&pool, ch, &r16, l, m, closed.0, closed.1, 1800, 3600).await;
    let b16 = deleg(&pool, ch, &r16, l2, m, closed.0, closed.1, 600, 1200).await;
    report(&r16).await;
    assert_eq!(item(&pool, &a16).await.1, None, "누구 것인지 모른다");
    assert_eq!(item(&pool, &b16).await.1, None, "누구 것인지 모른다");
    // 위임 글이 아닌 글로 깬 턴도 같다.
    report_woken(&r16, &r16, "하나 더 확인했다").await;
    assert_eq!(item(&pool, &a16).await.1, None);
    assert_eq!(item(&pool, &b16).await.1, None);
    // 본문이 위임자 한 쪽을 짚으면 그 위임자의 위임에 싣는다(더 최근의 남의 위임이 아니라).
    let m16 = report_with(&r16, "@lr-lead 하나 더 확인했다").await;
    assert_eq!(item(&pool, &a16).await.1, Some(m16));
    assert_eq!(item(&pool, &b16).await.1, None);
    // 둘 다 짚으면 다시 모른다 — 새로 싣지 않는다.
    let before = item(&pool, &a16).await.1;
    report_with(&r16, "@lr-lead @lr-lead2 하나 더 확인했다").await;
    assert_eq!(item(&pool, &a16).await.1, before);
    assert_eq!(item(&pool, &b16).await.1, None);
    // 깨운 글이 본문보다 먼저다 — B 의 위임 글로 깬 턴이면 A 를 짚어도 B 의 위임에 싣는다.
    let m16b = report_woken(&r16, &deleg_msg(&pool, &b16).await, "@lr-lead 참고").await;
    assert_eq!(item(&pool, &b16).await.1, Some(m16b));

    // ⑰ 창 밖에 닫힌 남의 위임은 모호함을 만들지 않는다 — 창 안의 위임자가 하나면 예전대로 싣는다.
    let r17 = thread(&pool, ch, &alice.id).await;
    let b17 = deleg(
        &pool,
        ch,
        &r17,
        l2,
        m,
        closed.0,
        closed.1,
        7 * 3600,
        8 * 3600,
    )
    .await;
    let a17 = deleg(&pool, ch, &r17, l, m, closed.0, closed.1, 600, 9 * 3600).await;
    let m17 = report(&r17).await;
    assert_eq!(item(&pool, &a17).await.1, Some(m17));
    assert_eq!(item(&pool, &b17).await.1, None);
}
