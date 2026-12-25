//! 머지 큐 감시(`source: merge_queue`)를 실제 Postgres 로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//!
//! 에이전트는 공개 채널에서 `channel_member` 행 없이 일하고, 1회 승인·위임장 줄로 머지하면 `account_grant` 도 없다. 그 조건에서
//! 감시가 걸리고(멤버 행만 보던 앞판은 조용히 안 걸었다), 머지되면 🔀 줄 하나와 큐에 넣은 에이전트·그 위임자의 깨움이 서는지 본다.
use harkroom_server::core::mcp::pr_watch::auto_watch_on_queued;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::pr_watch_status::{Status, report_status};
use sqlx::PgPool;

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
    assert_eq!(wakes(&admin, &queuer, &thread).await, 2);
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
    assert_eq!(wakes(&admin, &queuer, &thread).await, q0 + 1);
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
