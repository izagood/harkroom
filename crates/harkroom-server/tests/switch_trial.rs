//! 스위치 시험(SW3)을 실제 Postgres 로 본다 — 시험을 열면 시험 범위 줄만 서고(전체 값은 그대로), 판정은 시험 계정이 시험이
//! 열린 뒤 남긴 측정 줄만 세고, 통과이고 등급이 저절로일 때만 전체 줄이 서고, 카드 등급·실패·걷음은 아무것도 켜지 않는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
//! 스위치 사본은 프로세스에 하나라 한 시험 안에서 차례로 본다.
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::switch_trial::{
    Closed, Criterion, Refusal, Spec, judge_open, notify, open,
};
use harkroom_server::core::switches::{
    CRED_NO_BUSY, PROGRESS_SCOPE, WAIT_BASIS, WORKDIR_PROGRESS, account_scope, read, read_for,
    reload,
};
use sqlx::PgPool;

const KIND: &str = "sw3.test";
const CRIT: &[Criterion] = &[Criterion {
    name: "refused",
    kind: KIND,
    detail: Some(("verdict", "refused")),
    min: 2,
}];
const SPECS: &[Spec] = &[
    Spec {
        key: "HARKROOM_WAIT_BASIS",
        target: "on",
        criteria: CRIT,
        deadline_secs: 600,
        script: "test",
    },
    Spec {
        key: "HARKROOM_CRED_NO_BUSY",
        target: "on",
        criteria: CRIT,
        deadline_secs: 600,
        script: "test",
    },
    Spec {
        key: "HARKROOM_PROGRESS_SCOPE",
        target: "work",
        criteria: CRIT,
        deadline_secs: 600,
        script: "test",
    },
    Spec {
        key: "HARKROOM_WORKDIR_PROGRESS",
        target: "on",
        criteria: CRIT,
        deadline_secs: 600,
        script: "test",
    },
];

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

async fn count(admin: &PgPool, sql: &'static str, binds: &[&str]) -> i64 {
    let mut q = sqlx::query_scalar(sql);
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

/// 측정 줄 하나 — `ago_secs` 초 전에 남긴 것으로.
async fn event(admin: &PgPool, account: &str, verdict: &str, ago_secs: i64) {
    sqlx::query(
        "insert into measure_event (kind, account_id, detail, created_at) \
         values ($1, $2::uuid, jsonb_build_object('verdict', $3::text, 'trial', true), now() - make_interval(secs => $4::int8))",
    )
    .bind(KIND)
    .bind(account)
    .bind(verdict)
    .bind(ago_secs)
    .execute(admin)
    .await
    .unwrap();
}

async fn value_rows(admin: &PgPool, key: &str, scope: &str) -> i64 {
    count(
        admin,
        "select count(*)::int8 from switch_value where key = $1 and scope = $2",
        &[key, scope],
    )
    .await
}

async fn status(admin: &PgPool, id: &str) -> String {
    one(
        admin,
        "select status from switch_trial where id = $1::uuid",
        &[id],
    )
    .await
}

#[tokio::test]
async fn a_trial_is_scoped_judged_by_the_server_and_written_only_on_an_auto_pass() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    // 시험 범위 줄은 장치가 켜져 있을 때만 읽힌다. 장치 설정은 처음 읽힐 때 한 번만 읽힌다 — 이 바이너리의 시험은 이것 하나다.
    unsafe {
        std::env::set_var("HARKROOM_SWITCH_TRIAL", "on");
    }
    let admin = PgPool::connect(&url).await.unwrap();
    for sql in [
        "delete from switch_trial",
        "delete from switch_value",
        "delete from measure_event where kind = 'sw3.test'",
    ] {
        sqlx::query(sql).execute(&admin).await.unwrap();
    }
    let human = one(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &["sw3_human"],
    )
    .await;
    let trial_acc = agent(&admin, "sw3_trial").await;
    let other = agent(&admin, "sw3_other").await;
    let opener = agent(&admin, "sw3_opener").await;
    let ch = one(
        &admin,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &["sw3-trial", &human],
    )
    .await;
    for m in [&human, &opener] {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(m)
        .execute(&admin)
        .await
        .unwrap();
    }
    let root = one(
        &admin,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'trial', 'user') returning id::text",
        &[&ch, &human],
    )
    .await;
    let spec = |key: &str| SPECS.iter().find(|s| s.key == key).unwrap();

    // ① 열기 — 시험 범위 줄만 선다. 전체 값은 그대로이고 시험 계정에게만 보인다.
    let opened = open(
        &admin,
        &WAIT_BASIS,
        "on",
        spec(WAIT_BASIS.key),
        &trial_acc,
        &opener,
        &ch,
        &root,
        None,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(status(&admin, &opened.id).await, "open");
    assert_eq!(value_rows(&admin, WAIT_BASIS.key, "all").await, 0);
    assert_eq!(
        value_rows(&admin, WAIT_BASIS.key, &account_scope(&trial_acc)).await,
        1
    );
    assert_eq!(reload(&admin).await.unwrap(), 0);
    assert_eq!(read(&WAIT_BASIS), "off");
    assert_eq!(read_for(&WAIT_BASIS, Some(&trial_acc)), "on");
    assert_eq!(read_for(&WAIT_BASIS, Some(&trial_acc.to_uppercase())), "on");
    assert_eq!(read_for(&WAIT_BASIS, Some(&other)), "off");
    assert_eq!(read_for(&WAIT_BASIS, None), "off");

    // ② 한 스위치에 열린 시험은 하나. 사람 계정은 시험 계정이 못 된다.
    assert_eq!(
        open(
            &admin,
            &WAIT_BASIS,
            "on",
            spec(WAIT_BASIS.key),
            &trial_acc,
            &opener,
            &ch,
            &root,
            None
        )
        .await
        .unwrap(),
        Err(Refusal::TrialOpen)
    );
    assert_eq!(
        open(
            &admin,
            &CRED_NO_BUSY,
            "on",
            spec(CRED_NO_BUSY.key),
            &human,
            &opener,
            &ch,
            &root,
            None
        )
        .await
        .unwrap(),
        Err(Refusal::NotAgent)
    );

    // ③ 판정 — 세는 것은 시험 계정이 시험이 열린 뒤 남긴, 조건에 맞는 줄뿐이다.
    assert!(judge_open(&admin, SPECS).await.unwrap().is_empty());
    event(&admin, &trial_acc, "refused", 0).await;
    event(&admin, &other, "refused", 0).await; // 다른 계정
    event(&admin, &opener, "refused", 0).await; // 시험을 연 이
    event(&admin, &trial_acc, "accepted", 0).await; // 다른 갈래
    event(&admin, &trial_acc, "refused", 3600).await; // 시험이 열리기 전
    // 시험 값이 적용됐다는 표지가 없는 줄 — 시험 계정이 남겼어도 세지 않는다.
    sqlx::query(
        "insert into measure_event (kind, account_id, detail) \
         values ($1, $2::uuid, jsonb_build_object('verdict', 'refused'))",
    )
    .bind(KIND)
    .bind(&trial_acc)
    .execute(&admin)
    .await
    .unwrap();
    assert!(judge_open(&admin, SPECS).await.unwrap().is_empty());
    assert_eq!(status(&admin, &opened.id).await, "open");
    assert_eq!(value_rows(&admin, WAIT_BASIS.key, "all").await, 0);

    // ④ 통과(등급 저절로) — 전체 줄이 서고 시험 범위 줄은 걷힌다.
    event(&admin, &trial_acc, "refused", 0).await;
    let settled = judge_open(&admin, SPECS).await.unwrap();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].closed, Closed::Passed);
    assert_eq!(settled[0].result[0]["got"], 2);
    assert_eq!(status(&admin, &opened.id).await, "passed");
    assert_eq!(value_rows(&admin, WAIT_BASIS.key, "all").await, 1);
    assert_eq!(
        value_rows(&admin, WAIT_BASIS.key, &account_scope(&trial_acc)).await,
        0
    );
    assert_eq!(reload(&admin).await.unwrap(), 1);
    assert_eq!(read(&WAIT_BASIS), "on");
    // 닫힌 시험은 다시 판정하지 않는다.
    assert!(judge_open(&admin, SPECS).await.unwrap().is_empty());

    // ⑤ 결과 줄 — 시험을 연 스레드에 서고 시험을 연 에이전트의 깨움 행이 선다.
    let st = PostState {
        read: admin.clone(),
        write: admin.clone(),
        implicit_ok: false,
    };
    assert!(notify(&st, &settled[0]).await.unwrap());
    assert_eq!(
        count(
            &admin,
            "select count(*)::int8 from message where thread_root_id = $1::uuid and author_id = $2::uuid \
               and meta->'switchTrial'->>'status' = 'passed'",
            &[&root, &opener],
        )
        .await,
        1
    );
    assert_eq!(
        count(
            &admin,
            "select count(*)::int8 from agent_wake k join message m on m.id = k.message_id \
              where k.account_id = $1::uuid and m.thread_root_id = $2::uuid",
            &[&opener, &root],
        )
        .await,
        1
    );

    // ⑥ 통과(등급 카드) — 켜지 않는다.
    let card = open(
        &admin,
        &CRED_NO_BUSY,
        "on",
        spec(CRED_NO_BUSY.key),
        &trial_acc,
        &opener,
        &ch,
        &root,
        None,
    )
    .await
    .unwrap()
    .unwrap();
    event(&admin, &trial_acc, "refused", 0).await;
    event(&admin, &trial_acc, "refused", 0).await;
    let settled = judge_open(&admin, SPECS).await.unwrap();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].closed, Closed::NeedsCard);
    assert_eq!(status(&admin, &card.id).await, "needs_card");
    assert_eq!(
        count(
            &admin,
            "select count(*)::int8 from switch_value where key = $1",
            &[CRED_NO_BUSY.key]
        )
        .await,
        0
    );

    // ⑦ 실패 — 기한까지 조건을 못 채우면 시험 범위만 걷는다.
    // 아래에서 기한을 지나게 하려고 연 시각을 뒤로 당기므로, 앞 경우들이 남긴 측정 줄은 먼저 지운다(당긴 창에 들어와 세어진다).
    sqlx::query("delete from measure_event where kind = $1 and account_id = $2::uuid")
        .bind(KIND)
        .bind(&trial_acc)
        .execute(&admin)
        .await
        .unwrap();
    let failing = open(
        &admin,
        &PROGRESS_SCOPE,
        "work",
        spec(PROGRESS_SCOPE.key),
        &trial_acc,
        &opener,
        &ch,
        &root,
        None,
    )
    .await
    .unwrap()
    .unwrap();
    event(&admin, &trial_acc, "refused", 0).await;
    assert!(judge_open(&admin, SPECS).await.unwrap().is_empty());
    sqlx::query(
        "update switch_trial set opened_at = now() - interval '2 hours', deadline_at = now() - interval '1 hour' \
          where id = $1::uuid",
    )
    .bind(&failing.id)
    .execute(&admin)
    .await
    .unwrap();
    let settled = judge_open(&admin, SPECS).await.unwrap();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].closed, Closed::Failed);
    assert_eq!(status(&admin, &failing.id).await, "failed");
    assert_eq!(
        count(
            &admin,
            "select count(*)::int8 from switch_value where key = $1",
            &[PROGRESS_SCOPE.key]
        )
        .await,
        0
    );
    assert_eq!(reload(&admin).await.unwrap(), 1);
    assert_eq!(read(&PROGRESS_SCOPE), "thread");

    // ⑧ 걷음 — 통과 조건이 이 서버에 없는 시험은 켜지 않고 닫는다.
    let gone = open(
        &admin,
        &WORKDIR_PROGRESS,
        "on",
        spec(WORKDIR_PROGRESS.key),
        &trial_acc,
        &opener,
        &ch,
        &root,
        None,
    )
    .await
    .unwrap()
    .unwrap();
    let settled = judge_open(&admin, &[]).await.unwrap();
    assert_eq!(settled.len(), 1);
    assert_eq!(settled[0].closed, Closed::Withdrawn);
    assert_eq!(status(&admin, &gone.id).await, "withdrawn");
    assert_eq!(
        count(
            &admin,
            "select count(*)::int8 from switch_value where key = $1",
            &[WORKDIR_PROGRESS.key]
        )
        .await,
        0
    );

    // ⑨ 다시 열기는 스위치마다 24시간에 3번.
    for _ in 0..2 {
        sqlx::query(
            "insert into switch_trial (key, target, account_id, channel_id, thread_root_id, deadline_at, status, closed_at) \
             values ($1, 'on', $2::uuid, $3::uuid, $4::uuid, now() + interval '1 minute', 'failed', now())",
        )
        .bind(WAIT_BASIS.key)
        .bind(&trial_acc)
        .bind(&ch)
        .bind(&root)
        .execute(&admin)
        .await
        .unwrap();
    }
    assert_eq!(
        open(
            &admin,
            &WAIT_BASIS,
            "on",
            spec(WAIT_BASIS.key),
            &trial_acc,
            &opener,
            &ch,
            &root,
            None
        )
        .await
        .unwrap(),
        Err(Refusal::TooManyTrials)
    );

    // 연 이 = 시험 계정은 열 수 없다(제 시험을 제 행동으로 채우지 못한다).
    assert_eq!(
        open(
            &admin,
            &WORKDIR_PROGRESS,
            "on",
            spec(WORKDIR_PROGRESS.key),
            &trial_acc,
            &trial_acc,
            &ch,
            &root,
            None
        )
        .await
        .unwrap(),
        Err(Refusal::SelfTrial)
    );

    // 시험 행 없이 남은 시험 범위 줄(채널·계정 삭제로 시험 행만 사라진 경우)은 판정이 걷는다 — 전체 줄은 그대로.
    sqlx::query(
        "insert into switch_value (key, scope, value) values ($1, $2, 'on'), ($1, 'all', 'on') \
         on conflict (key, scope) do nothing",
    )
    .bind(WORKDIR_PROGRESS.key)
    .bind(account_scope(&other))
    .execute(&admin)
    .await
    .unwrap();
    judge_open(&admin, SPECS).await.unwrap();
    assert_eq!(
        value_rows(&admin, WORKDIR_PROGRESS.key, &account_scope(&other)).await,
        0
    );
    assert_eq!(value_rows(&admin, WORKDIR_PROGRESS.key, "all").await, 1);

    // 표가 받지 않는 꼴 — 계정 꼴이 아닌 시험 범위.
    assert!(
        sqlx::query("insert into switch_value (key, scope, value) values ('HARKROOM_WAIT_BASIS', 'account:me', 'on')")
            .execute(&admin)
            .await
            .is_err()
    );

    for sql in [
        "delete from switch_trial",
        "delete from switch_value",
        "delete from measure_event where kind = 'sw3.test'",
    ] {
        sqlx::query(sql).execute(&admin).await.unwrap();
    }
    assert_eq!(reload(&admin).await.unwrap(), 0);
    assert_eq!(read(&WAIT_BASIS), "off");
}
