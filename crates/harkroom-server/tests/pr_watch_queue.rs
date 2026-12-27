//! 머지 큐 감시(`source: merge_queue`)를 실제 Postgres 로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! 에이전트는 공개 채널에서 `channel_member` 행 없이 일하고, 1회 승인·위임장 줄로 머지하면 `account_grant` 도 없다. 그 조건에서
//! 감시가 걸리고(멤버 행만 보던 앞판은 조용히 안 걸었다), 머지되면 🔀 줄 하나와 큐에 넣은 에이전트·그 위임자의 깨움이 서는지 본다.
use harkroom_server::core::mcp::pr_watch::auto_watch_on_queued;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::pr_watch_status::{Check, Status, report_status};
use harkroom_server::core::wake_only::INBOX_SHAPE;
use sqlx::PgPool;

const M294: &str = include_str!("../migrations/294_pr_watch_wake_backlog.sql");
const OPERATOR_SQL: &str = "insert into operator(name, owner_account_id, token_hash) values ($1, $2::uuid, md5(random()::text)) returning id::text";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

async fn one(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(admin).await.unwrap()
}

async fn agent(admin: &PgPool, handle: &str) -> String {
    let a = one(admin, "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", &[handle]).await;
    sqlx::query("insert into agent_config(account_id) values ($1::uuid)")
        .bind(&a)
        .execute(admin)
        .await
        .unwrap();
    a
}

async fn root(admin: &PgPool, ch: &str, author: &str) -> String {
    one(admin, "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'hi', 'user', '{}') returning id::text", &[ch, author]).await
}

async fn wakes(admin: &PgPool, account: &str, thread: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from wake i join message m on m.id = i.message_id \
          where i.account_id = $1::uuid and i.reason = 'wake' and i.state <> 'canceled' and m.thread_root_id = $2::uuid",
    )
    .bind(account)
    .bind(thread)
    .fetch_one(admin)
    .await
    .unwrap()
}

async fn lines(admin: &PgPool, thread: &str) -> Vec<String> {
    sqlx::query_scalar(
        "select body from message where thread_root_id = $1::uuid and kind = 'system' order by seq",
    )
    .bind(thread)
    .fetch_all(admin)
    .await
    .unwrap()
}

fn status(state: &str) -> Status {
    Status {
        state: state.into(),
        head: HEAD.into(),
        ..Status::default()
    }
}

fn queued(in_queue: bool, reason: Option<&str>) -> Status {
    Status {
        in_queue: Some(in_queue),
        removed: reason.map(str::to_owned),
        ..status("OPEN")
    }
}

#[tokio::test]
async fn queue_watch_without_member_row_or_grant() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: admin.clone(),
        write: admin.clone(),
        implicit_ok: false,
    };
    let human = one(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["qw_human"]).await;
    let queuer = agent(&admin, "qw_queuer").await;
    let lead = agent(&admin, "qw_lead").await;
    let other = agent(&admin, "qw_other").await;
    // 공개 채널 — 아무도 멤버 행이 없다. 비공개 채널 — 멤버가 아니면 못 본다.
    let open = one(
        &admin,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        &["qw-open"],
    )
    .await;
    let closed = one(&admin, "insert into channel(name, kind, visibility) values ($1, 'standard', 'private') returning id::text", &["qw-closed"]).await;
    let thread = root(&admin, &open, &human).await;
    let hidden = root(&admin, &closed, &human).await;
    let members: i64 = sqlx::query_scalar("select count(*) from channel_member")
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(members, 0, "멤버 행 없이 본다");

    // 위임자 → 큐에 넣은 에이전트, 아직 열린 의무.
    let call = one(&admin, "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) values ($1::uuid, $2::uuid, 'do', 'user', $3::uuid, '{}') returning id::text", &[&open, &lead, &thread]).await;
    let delegation = one(
        &admin,
        "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour') returning id::text",
        &[&call, &lead, &open, &thread],
    )
    .await;
    sqlx::query("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)")
        .bind(&delegation)
        .bind(&queuer)
        .execute(&admin)
        .await
        .unwrap();

    // 못 보는 채널·답글(머리 아님)·틀린 모양은 걸지 않고 까닭을 돌려준다.
    assert_eq!(
        auto_watch_on_queued(&admin, &queuer, "o/r", 7, HEAD, &closed, &hidden, None)
            .await
            .unwrap(),
        Err("forbidden")
    );
    assert_eq!(
        auto_watch_on_queued(&admin, &queuer, "o/r", 7, HEAD, &open, &call, None)
            .await
            .unwrap(),
        Err("forbidden")
    );
    assert_eq!(
        auto_watch_on_queued(&admin, &queuer, "o/r", 7, "short", &open, &thread, None)
            .await
            .unwrap(),
        Err("bad_request")
    );
    // 공개 채널의 스레드 머리 — 멤버 행이 없어도 걸린다.
    let watch = auto_watch_on_queued(&admin, &queuer, "O/R", 7, HEAD, &open, &thread, None)
        .await
        .unwrap()
        .expect("감시가 걸린다");
    let source: String = sqlx::query_scalar(
        "select source from pr_watch_subscriber where watch_id = $1::uuid and account_id = $2::uuid",
    )
    .bind(&watch)
    .bind(&queuer)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(source, "merge_queue");

    // 구독하지 않은 에이전트의 보고는 받지 않는다.
    assert_eq!(
        report_status(&st, &other, &watch, &status("OPEN"))
            .await
            .unwrap(),
        Err("not_found")
    );
    // 아직 열림 — grant 가 없어도 보고는 받고(큐 감시), 보통 감시 줄이 선다. 위임자는 아직 깨우지 않는다.
    let grants: i64 = sqlx::query_scalar("select count(*) from account_grant")
        .fetch_one(&admin)
        .await
        .unwrap();
    assert_eq!(grants, 0, "account_grant 없이 본다");
    assert_eq!(
        report_status(&st, &queuer, &watch, &status("OPEN"))
            .await
            .unwrap(),
        Ok((true, "open"))
    );
    assert_eq!(wakes(&admin, &lead, &thread).await, 0);
    // 진행만 알린 줄이다 — 줄은 서고 큐에 넣은 에이전트도 깨우지 않는다.
    assert_eq!(lines(&admin, &thread).await.len(), 1);
    assert_eq!(wakes(&admin, &queuer, &thread).await, 0);
    // 머지됨 — 🔀 줄 하나, 큐에 넣은 에이전트와 위임자가 깨어난다. 감시는 끝난다.
    assert_eq!(
        report_status(&st, &queuer, &watch, &status("MERGED"))
            .await
            .unwrap(),
        Ok((true, "done"))
    );
    let got = lines(&admin, &thread).await;
    assert_eq!(
        got.last().map(String::as_str),
        Some("🔀 o/r#7 머지됨 · head aaaaaaaaa (머지 큐 감시)")
    );
    assert_eq!(got.len(), 2);
    assert_eq!(wakes(&admin, &queuer, &thread).await, 1);
    assert_eq!(wakes(&admin, &lead, &thread).await, 1);
    assert_eq!(wakes(&admin, &other, &thread).await, 0);
    // 끝난 감시에는 더 보고할 수 없다.
    assert_eq!(
        report_status(&st, &queuer, &watch, &status("MERGED"))
            .await
            .unwrap(),
        Err("not_found")
    );

    // 머지 없이 닫힘 — 큐에서 빠졌다는 줄. 의무가 닫힌 위임자는 깨우지 않는다.
    sqlx::query("update team_delegation_item set outcome = 'done', closed_at = now() where delegation_id = $1::uuid")
        .bind(&delegation)
        .execute(&admin)
        .await
        .unwrap();
    let again = auto_watch_on_queued(&admin, &queuer, "o/r", 8, HEAD, &open, &thread, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        report_status(&st, &queuer, &again, &status("CLOSED"))
            .await
            .unwrap(),
        Ok((true, "done"))
    );
    assert_eq!(
        lines(&admin, &thread).await.last().map(String::as_str),
        Some("📤 o/r#8 머지 큐에서 빠짐 — 머지되지 않고 닫혔다 · head aaaaaaaaa (머지 큐 감시)")
    );
    assert_eq!(wakes(&admin, &lead, &thread).await, 1);

    // 큐에서만 빠짐(PR 은 열려 있다) — 「큐 안」을 본 뒤 「큐 밖」이 오면 📤 줄 하나, 감시는 gone, 큐에 넣은 에이전트와
    // 열린 의무의 위임자가 깨어난다. 다시 넣으면 새 감시가 걸린다.
    sqlx::query("update team_delegation_item set outcome = null, closed_at = null where delegation_id = $1::uuid")
        .bind(&delegation)
        .execute(&admin)
        .await
        .unwrap();
    let third = auto_watch_on_queued(&admin, &queuer, "o/r", 10, HEAD, &open, &thread, None)
        .await
        .unwrap()
        .unwrap();
    // 첫 보고가 「큐 밖」 — 한 번으로는 끝내지 않는다(넣은 직후의 읽기일 수 있다).
    assert_eq!(
        report_status(&st, &queuer, &third, &queued(false, None))
            .await
            .unwrap(),
        Ok((true, "open"))
    );
    assert_eq!(
        report_status(&st, &queuer, &third, &queued(true, None))
            .await
            .unwrap(),
        Ok((true, "open"))
    );
    // 같은 값의 되풀이는 줄을 세우지 않는다.
    let before = lines(&admin, &thread).await.len();
    assert_eq!(
        report_status(&st, &queuer, &third, &queued(true, None))
            .await
            .unwrap(),
        Ok((false, "open"))
    );
    assert_eq!(lines(&admin, &thread).await.len(), before);
    let (q0, l0) = (
        wakes(&admin, &queuer, &thread).await,
        wakes(&admin, &lead, &thread).await,
    );
    assert_eq!(
        report_status(&st, &queuer, &third, &queued(false, Some("FAILED_CHECKS")))
            .await
            .unwrap(),
        Ok((true, "gone"))
    );
    let got = lines(&admin, &thread).await;
    assert_eq!(got.len(), before + 1);
    assert_eq!(
        got.last().map(String::as_str),
        Some(
            "📤 o/r#10 머지 큐에서 빠짐 — PR 은 열려 있다 · 까닭: FAILED_CHECKS · head aaaaaaaaa (머지 큐 감시)"
        )
    );
    // 「큐에 듦」으로 선 앞 깨움은 이 줄이 갈음한다 — 하나 닫히고 하나 선다.
    assert_eq!(wakes(&admin, &queuer, &thread).await, q0);
    assert_eq!(wakes(&admin, &lead, &thread).await, l0 + 1);
    let (state, dequeued): (String, Option<bool>) = sqlx::query_as(
        "select w.state, (m.meta->'prWatch'->>'dequeued')::boolean from pr_watch w, message m \
          where w.id = $1::uuid and m.thread_root_id = $2::uuid and m.kind = 'system' order by m.seq desc limit 1",
    )
    .bind(&third)
    .bind(&thread)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!((state.as_str(), dequeued), ("gone", Some(true)));
    assert_eq!(
        report_status(&st, &queuer, &third, &queued(false, None))
            .await
            .unwrap(),
        Err("not_found")
    );
    let renewed = auto_watch_on_queued(&admin, &queuer, "o/r", 10, HEAD, &open, &thread, None)
        .await
        .unwrap()
        .expect("다시 넣으면 새 감시");
    assert_ne!(renewed, third);
    // 큐 칸을 안 보내는 오퍼레이터(옛 판)의 보고는 전과 같다 — 열려 있는 동안 끝내지 않는다.
    assert_eq!(
        report_status(&st, &queuer, &renewed, &status("OPEN"))
            .await
            .unwrap(),
        Ok((true, "open"))
    );
    assert_eq!(
        report_status(&st, &queuer, &renewed, &status("OPEN"))
            .await
            .unwrap(),
        Ok((false, "open"))
    );

    // 손으로 건 감시(`manual`)는 앞판 그대로 — grant 가 없으면 보고를 받지 않는다.
    let manual = one(&admin, "insert into pr_watch(repo, number, head, until, expires_at) values ('o/r', 9, $1, 'merged', now() + interval '1 hour') returning id::text", &[HEAD]).await;
    sqlx::query("insert into pr_watch_subscriber(watch_id, account_id, channel_id, thread_root_id) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)")
        .bind(&manual)
        .bind(&other)
        .bind(&open)
        .bind(&thread)
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(
        report_status(&st, &other, &manual, &status("MERGED"))
            .await
            .unwrap(),
        Err("not_granted")
    );
}

/// 계정당 열린 감시 수 상한(옛 20)은 없다 — 한 에이전트가 PR 25개를 동시에 지켜볼 수 있다.
#[tokio::test]
async fn many_open_watches_per_account() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["qwm_human"]).await;
    let watcher = agent(&admin, "qwm_watcher").await;
    let open = one(
        &admin,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        &["qwm-open"],
    )
    .await;
    let thread = root(&admin, &open, &human).await;
    for n in 1..=25_i64 {
        let r = auto_watch_on_queued(&admin, &watcher, "o/many", n, HEAD, &open, &thread, None)
            .await
            .unwrap();
        assert!(r.is_ok(), "watch #{n}: {r:?}");
    }
    let open_watches: i64 = sqlx::query_scalar(
        "select count(distinct w.id) from pr_watch_subscriber s join pr_watch w on w.id = s.watch_id \
          where s.account_id = $1::uuid and w.state = 'open'",
    )
    .bind(&watcher)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!(open_watches, 25);
}

/// 보고 하나(열린 PR, 체크 목록).
fn with_checks(checks: &[(&str, &str)]) -> Status {
    Status {
        checks: checks
            .iter()
            .map(|(n, k)| Check {
                name: (*n).into(),
                conclusion: (*k).into(),
            })
            .collect(),
        ..status("OPEN")
    }
}

/// 스레드의 열린 깨움 글 id(오래된 순).
async fn open_wakes(admin: &PgPool, account: &str, thread: &str) -> Vec<String> {
    sqlx::query_scalar(
        "select w.message_id::text from wake w join message m on m.id = w.message_id \
          where w.account_id = $1::uuid and coalesce(m.thread_root_id, m.id) = $2::uuid \
            and w.state in ('pending', 'delivered') order by w.wire_id",
    )
    .bind(account)
    .bind(thread)
    .fetch_all(admin)
    .await
    .unwrap()
}

async fn last_line(admin: &PgPool, thread: &str) -> String {
    one(admin, "select id::text from message where thread_root_id = $1::uuid and kind = 'system' order by seq desc limit 1", &[thread]).await
}

/// 진행은 깨우지 않고, 새 실패·끝은 깨우며, 새 깨움은 같은 감시의 아직 안 뜬 앞 깨움만 갈음한다.
#[tokio::test]
async fn progress_does_not_pile_up_wakes() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: admin.clone(),
        write: admin.clone(),
        implicit_ok: false,
    };
    let human = one(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["pp_human"]).await;
    let me = agent(&admin, "pp_agent").await;
    let ch = one(
        &admin,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        &["pp-open"],
    )
    .await;
    let thread = root(&admin, &ch, &human).await;
    // 사람 글로 선 깨움 — 감시가 무엇을 하든 남는다. 번호 0 은 수열이 주는 어느 번호보다 앞이다.
    sqlx::query("insert into wake(account_id, message_id, reason, wire_id, origin) values ($1::uuid, $2::uuid, 'mention', 0, 'human_post')")
        .bind(&me)
        .bind(&thread)
        .execute(&admin)
        .await
        .unwrap();
    let watch = |n: i32| {
        let (admin, me, ch, thread) = (admin.clone(), me.clone(), ch.clone(), thread.clone());
        async move {
            auto_watch_on_queued(&admin, &me, "o/pp", n.into(), HEAD, &ch, &thread, None)
                .await
                .unwrap()
                .unwrap()
        }
    };
    let (a, b) = (watch(1).await, watch(2).await);
    let send = async |w: &str, s: Status| {
        report_status(&st, &me, w, &s).await.unwrap().unwrap();
        last_line(&admin, &thread).await
    };

    // 대기 → 도는 중 → 하나 통과: 줄은 셋, 깨움은 없다.
    for s in [
        with_checks(&[("x", "QUEUED"), ("y", "QUEUED")]),
        with_checks(&[("x", "IN_PROGRESS"), ("y", "QUEUED")]),
        with_checks(&[("x", "SUCCESS"), ("y", "IN_PROGRESS")]),
    ] {
        send(&a, s).await;
    }
    assert_eq!(lines(&admin, &thread).await.len(), 3);
    assert_eq!(
        open_wakes(&admin, &me, &thread).await,
        std::slice::from_ref(&thread)
    );

    // 다른 감시의 실패 — 깨운다. 이 깨움은 `a` 의 새 줄이 닫지 않는다.
    let other = send(&b, with_checks(&[("x", "FAILURE"), ("y", "QUEUED")])).await;
    // `a` 의 새 실패 — 깨운다. 다시 돌려 진행으로 돌아가면 깨우지 않고, 앞 깨움도 남는다.
    let bad = send(&a, with_checks(&[("x", "SUCCESS"), ("y", "FAILURE")])).await;
    send(&a, with_checks(&[("x", "SUCCESS"), ("y", "QUEUED")])).await;
    assert_eq!(
        open_wakes(&admin, &me, &thread).await,
        [thread.clone(), other.clone(), bad.clone()]
    );
    // 또 실패 — 앞 깨움을 갈음한다.
    let worse = send(&a, with_checks(&[("x", "SUCCESS"), ("y", "TIMED_OUT")])).await;
    assert_eq!(
        open_wakes(&admin, &me, &thread).await,
        [thread.clone(), other.clone(), worse.clone()]
    );
    // 닫힌 앞 깨움은 끝난 줄이다 — 닫은 시각이 있고, 부름 줄을 읽는 문장(`INBOX_SHAPE`)에 다시 나오지 않아 「답 없음」으로 불리지 않는다.
    let closed: bool = sqlx::query_scalar(
        "select closed_at is not null and state = 'canceled' from wake where message_id = $1::uuid",
    )
    .bind(&bad)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert!(closed);
    let shape: &'static str = Box::leak(
        format!("select count(*) from {INBOX_SHAPE} i where i.account_id = $1::uuid and i.message_id = $2::uuid")
            .into_boxed_str(),
    );
    for (msg, n) in [(&bad, 0i64), (&worse, 1)] {
        let got: i64 = sqlx::query_scalar(shape)
            .bind(&me)
            .bind(msg)
            .fetch_one(&admin)
            .await
            .unwrap();
        assert_eq!(got, n);
    }
    // 러너가 쥔 깨움(도는 턴의 원인 글)은 끝 줄이 서도 닫지 않는다.
    sqlx::query("update wake set claimed_by = 'r1', claimed_until = now() + interval '1 minute' where message_id = $1::uuid")
        .bind(&worse)
        .execute(&admin)
        .await
        .unwrap();
    let merged = send(&a, status("MERGED")).await;
    // 임대가 살아 있는 깨움(`b` 의 앞 줄)도 같은 감시의 끝 줄이 서도 닫지 않는다.
    let op = one(&admin, OPERATOR_SQL, &["pp-op", &human]).await;
    sqlx::query("insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
                 values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '15 minutes')")
        .bind(&me)
        .bind(&op)
        .bind(&other)
        .bind(&ch)
        .bind(&thread)
        .execute(&admin)
        .await
        .unwrap();
    let closed_b = send(&b, status("CLOSED")).await;
    assert_eq!(
        open_wakes(&admin, &me, &thread).await,
        [thread.clone(), other, worse, merged, closed_b]
    );
}

/// 마이그레이션 294 — 쌓인 진행 깨움을 닫되 감시마다 가장 새 것·끝 줄·쥔 것·임대가 산 것·사람 글은 남긴다. 두 번 돌려도 같다.
#[tokio::test]
async fn backlog_migration_keeps_the_newest_and_running() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let human = one(&admin, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &["bm_human"]).await;
    let me = agent(&admin, "bm_agent").await;
    let ch = one(
        &admin,
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
        &["bm-open"],
    )
    .await;
    let op = one(&admin, OPERATOR_SQL, &["bm-op", &human]).await;
    let thread = root(&admin, &ch, &human).await;
    let elsewhere = root(&admin, &ch, &human).await;
    sqlx::query("insert into wake(account_id, message_id, reason, wire_id, origin) values ($1::uuid, $2::uuid, 'mention', 900000000, 'human_post')")
        .bind(&me)
        .bind(&thread)
        .execute(&admin)
        .await
        .unwrap();
    let (w1, w2, w3) = (
        "11111111-1111-4111-8111-111111111111",
        "22222222-2222-4222-8222-222222222222",
        "33333333-3333-4333-8333-333333333333",
    );
    let mut ids = Vec::new();
    for (n, (at, watch, state)) in [
        (&thread, w1, "open"),
        (&thread, w1, "open"),
        (&thread, w1, "open"),
        (&thread, w1, "open"),
        (&thread, w1, "done"),
        (&thread, w3, "done"),
        (&thread, w3, "open"),
        (&thread, w2, "open"),
        (&thread, w2, "open"),
        (&elsewhere, w2, "open"),
    ]
    .into_iter()
    .enumerate()
    {
        let m = one(
            &admin,
            "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) values ($1::uuid, $2::uuid, 'pr', 'system', $3::uuid, \
             jsonb_build_object('prWatch', jsonb_build_object('watchId', $4::text, 'state', $5::text))) returning id::text",
            &[&ch, &me, at, watch, state],
        )
        .await;
        sqlx::query("insert into wake(account_id, message_id, reason, wire_id, origin, state) values ($1::uuid, $2::uuid, 'wake', $3, 'pr_watch', 'delivered')")
            .bind(&me)
            .bind(&m)
            .bind(900_000_001 + i64::try_from(n).unwrap())
            .execute(&admin)
            .await
            .unwrap();
        ids.push(m);
    }
    // 1 은 러너가 쥐었고 2 는 임대가 살아 있다 — 둘 다 도는 턴의 원인 글이다.
    sqlx::query("update wake set claimed_by = 'r1', claimed_until = now() + interval '1 minute' where message_id = $1::uuid")
        .bind(&ids[1])
        .execute(&admin)
        .await
        .unwrap();
    sqlx::query("insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
                 values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '15 minutes')")
        .bind(&me)
        .bind(&op)
        .bind(&ids[2])
        .bind(&ch)
        .bind(&thread)
        .execute(&admin)
        .await
        .unwrap();
    // 닫히는 것: 감시 1 의 0·3(뒤에 끝 줄 4), 감시 2 의 7(뒤에 8). 다른 스레드의 9 는 그 스레드의 가장 새 것이다.
    // 감시 3 은 둘 다 남는다 — 끝 줄 5 는 뒤에 새 줄이 있어도, 6 은 뒤에 다른 감시의 줄이 있어도 닫지 않는다.
    for _ in 0..2 {
        sqlx::raw_sql(M294).execute(&admin).await.unwrap();
        let keep = [
            &thread, &ids[1], &ids[2], &ids[4], &ids[5], &ids[6], &ids[8],
        ];
        assert_eq!(
            open_wakes(&admin, &me, &thread).await,
            keep.map(Clone::clone)
        );
        assert_eq!(open_wakes(&admin, &me, &elsewhere).await, [ids[9].clone()]);
    }
}
