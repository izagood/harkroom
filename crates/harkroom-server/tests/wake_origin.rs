//! 깨움의 출처와 권한용 일(마이그레이션 280)을 실제 Postgres 로 본다 — 출처를 빼먹은 넣기와 모르는 출처를 거절하는지(284), 있던 「안 적힘」 행이 남는지,
//! 깨움과 같은 트랜잭션에서 적히는지, 일이 하나로 정해질 때만 임대·예약으로 이어지는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::mcp::turn_wake::reserve_sql;
use harkroom_server::core::turn_lease::{Issue, issue};
use harkroom_server::core::wake_origin::{
    self, AUTH_WORK_PRIVILEGES, Stamp, WakeOrigin, reservation, turn_work,
};
use harkroom_server::core::wake_write::write_now;
use sqlx::PgPool;

struct World {
    admin: PgPool,
    w: PgPool,
    agent: String,
    human: String,
    operator: String,
    ch: String,
}

async fn text(admin: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind((*b).to_owned());
    }
    q.fetch_one(admin).await.unwrap()
}

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    let missing = harkroom_server::write::missing_in(&w, AUTH_WORK_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "write role lacks {missing:?}");
    let agent = text(
        &admin,
        "insert into account(handle, display_name, kind) values ('wo-agent', 'a', 'agent') returning id::text",
        &[],
    )
    .await;
    let human = text(
        &admin,
        "insert into account(handle, display_name, kind, login_id) values ('wo-human', 'h', 'human', 'wo-human') returning id::text",
        &[],
    )
    .await;
    let operator = text(
        &admin,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'wo', md5(random()::text)) returning id::text",
        &[&human],
    )
    .await;
    let ch = text(
        &admin,
        "insert into channel(name, kind) values ('wo', 'standard') returning id::text",
        &[],
    )
    .await;
    Some(World {
        admin,
        w,
        agent,
        human,
        operator,
        ch,
    })
}

impl World {
    async fn message(&self) -> String {
        text(
            &self.admin,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&self.ch, &self.human],
        )
        .await
    }

    /// 일 하나(뿌리는 자기 자신). 스레드마다 하나라 스레드 머리를 새로 만든다.
    async fn work(&self) -> String {
        let root = self.message().await;
        text(
            &self.admin,
            "with n as (select gen_random_uuid() as id) \
             insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id) \
             select n.id, $1::uuid, $2::uuid, n.id, $3::uuid from n returning id::text",
            &[&self.ch, &root, &self.agent],
        )
        .await
    }

    /// 같은 트랜잭션에서 inbox 줄 + 깨움 행.
    async fn wake(&self, msg: &str, reason: &str, stamp: &Stamp) {
        let mut tx = self.admin.begin().await.unwrap();
        sqlx::query(
            "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, $3)",
        )
        .bind(&self.agent)
        .bind(msg)
        .bind(reason)
        .execute(&mut *tx)
        .await
        .unwrap();
        write_now(&mut tx, msg, std::slice::from_ref(&self.agent), stamp)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn wakes(&self, msg: &str) -> Vec<(String, String, Option<String>)> {
        sqlx::query_as(
            "select reason, origin, auth_work_id::text from wake where message_id = $1::uuid order by wire_id",
        )
        .bind(msg)
        .fetch_all(&self.admin)
        .await
        .unwrap()
    }

    async fn lease(&self, msg: &str) -> (String, Option<String>) {
        let Issue::Ok(l) = issue(&self.w, &self.agent, &self.operator, msg, None)
            .await
            .unwrap()
        else {
            panic!("no lease");
        };
        let work = sqlx::query_scalar(
            "select auth_work_id::text from secret_turn_lease where id = $1::uuid",
        )
        .bind(&l.lease_id)
        .fetch_one(&self.admin)
        .await
        .unwrap();
        (l.lease_id, work)
    }

    async fn end(&self, lease: &str) {
        sqlx::query("update secret_turn_lease set ended_at = now() where id = $1::uuid")
            .bind(lease)
            .execute(&self.admin)
            .await
            .unwrap();
    }

    async fn turn(&self, msg: &str) -> Option<String> {
        let mut c = self.w.acquire().await.unwrap();
        turn_work(&mut c, &self.agent, Some(msg)).await
    }
}

fn linked(origin: WakeOrigin, work: &str) -> Stamp {
    Stamp::for_test(origin, Some(work))
}

/// 옛 서버(280 앞)의 같이 쓰기 문장 — 출처 칸을 모른다.
const OLD_ALONG: &str = "insert into wake (account_id, message_id, channel_id, thread_root_id, work_id, reason, inbox_id, created_at, \
                           wire_id, team_id, via_edit, stale_notified_at) \
         select i.account_id, i.message_id, m.channel_id, coalesce(m.thread_root_id, m.id), null, i.reason, i.id, i.created_at, \
                i.id, i.team_id, i.via_edit, i.stale_notified_at \
           from inbox i join message m on m.id = i.message_id where i.message_id = $1::uuid";

fn code(e: &sqlx::Error) -> String {
    e.as_database_error().unwrap().code().unwrap().into_owned()
}

/// 출처를 빼먹은 넣기는 거절된다(284) — 옛 서버의 문장도 같다. 거절된 묶음에서는 inbox 줄도 남지 않는다.
#[tokio::test]
async fn a_wake_without_an_origin_is_refused() {
    let Some(x) = world().await else { return };
    let m = x.message().await;
    let mut tx = x.w.begin().await.unwrap();
    sqlx::query(
        "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, 'mention')",
    )
    .bind(&x.agent)
    .bind(&m)
    .execute(&mut *tx)
    .await
    .unwrap();
    let e = sqlx::query(OLD_ALONG)
        .bind(&m)
        .execute(&mut *tx)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "23502", "{e}");
    assert!(e.to_string().contains("\"origin\""), "{e}");
    tx.rollback().await.unwrap();
    assert!(x.wakes(&m).await.is_empty());
    let left: i64 = sqlx::query_scalar("select count(*) from inbox where message_id = $1::uuid")
        .bind(&m)
        .fetch_one(&x.admin)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// 284 파일을 280 직후 모양의 임시 표에 돌린다 — 280 앞에 있던 행과 옛 서버가 넣은 행이 있어도 통과하고 그대로 남는다. 그 뒤 빼먹은
/// 넣기는 거절되고, 파일에 적은 되돌리기 문장을 돌리면 다시 받는다. 임시 표라 다른 시험의 `wake` 를 잠그지 않는다.
#[tokio::test]
async fn dropping_the_default_keeps_old_rows() {
    const FILE: &str = include_str!("../migrations/284_wake_origin_required.sql");
    const UNDO: &str = "alter table wake alter column origin set default 'unrecorded';";
    assert!(FILE.contains(&format!("--   {UNDO}\n")));
    let Some(x) = world().await else { return };
    let mut c = x.admin.acquire().await.unwrap().detach();
    let put = "insert into wake (n) values (1)";
    for sql in [
        "create temp table wake (n int)",
        put,
        "alter table wake add column origin text not null default 'unrecorded'",
        put,
        FILE,
    ] {
        sqlx::raw_sql(sql).execute(&mut c).await.unwrap();
    }
    let e = sqlx::raw_sql(put).execute(&mut c).await.unwrap_err();
    assert_eq!(code(&e), "23502", "{e}");
    let count = "select count(*) from pg_temp.wake where origin = 'unrecorded'";
    let kept: i64 = sqlx::query_scalar(count).fetch_one(&mut c).await.unwrap();
    assert_eq!(kept, 2);
    sqlx::raw_sql(UNDO).execute(&mut c).await.unwrap();
    sqlx::raw_sql(put).execute(&mut c).await.unwrap();
    let again: i64 = sqlx::query_scalar(count).fetch_one(&mut c).await.unwrap();
    assert_eq!(again, 3);
}

/// 280 전부터 있던 「안 적힘」 행은 기본값을 걷은 뒤에도 고치고 닫을 수 있다. null·모르는 출처·출처 없는 일은 거절된다.
#[tokio::test]
async fn unrecorded_rows_still_close_and_bad_origins_are_refused() {
    let Some(x) = world().await else { return };
    let m = x.message().await;
    sqlx::query(
        "insert into wake (account_id, message_id, reason, origin) values ($1::uuid, $2::uuid, 'mention', 'unrecorded')",
    )
    .bind(&x.agent)
    .bind(&m)
    .execute(&x.admin)
    .await
    .unwrap();
    // 배달·닫기.
    for sql in [
        "update wake set state = 'delivered' where message_id = $1::uuid",
        "update wake set state = 'done', closed_at = now() where message_id = $1::uuid",
    ] {
        sqlx::query(sql).bind(&m).execute(&x.admin).await.unwrap();
    }
    // 거절 — 제약 이름까지 본다.
    for (sql, want) in [
        (
            "update wake set origin = null where message_id = $1::uuid",
            "23502",
        ),
        (
            "update wake set origin = '' where message_id = $1::uuid",
            "23514",
        ),
        (
            "update wake set origin = 'made_up' where message_id = $1::uuid",
            "23514",
        ),
        (
            "update wake set auth_work_id = gen_random_uuid() where message_id = $1::uuid",
            "23514",
        ),
    ] {
        let e = sqlx::query(sql)
            .bind(&m)
            .execute(&x.admin)
            .await
            .unwrap_err();
        assert_eq!(code(&e), want, "{sql}");
    }
    // 코드의 출처는 하나도 빠짐없이 DB 가 받는다.
    for o in WakeOrigin::ALL {
        sqlx::query("update wake set origin = $2 where message_id = $1::uuid")
            .bind(&m)
            .bind(o.as_str())
            .execute(&x.admin)
            .await
            .unwrap();
    }
}

/// 출처는 깨움 행과 같은 트랜잭션에 있다 — 되돌리면 함께 사라지고, 일을 몰라도 깨움은 남는다. 사유를 바꿔 적으면 출처도 따라간다.
#[tokio::test]
async fn origin_is_written_with_the_wake() {
    let Some(x) = world().await else { return };
    let m = x.message().await;
    let mut tx = x.w.begin().await.unwrap();
    sqlx::query(
        "insert into inbox(account_id, message_id, reason) values ($1::uuid, $2::uuid, 'dm')",
    )
    .bind(&x.agent)
    .bind(&m)
    .execute(&mut *tx)
    .await
    .unwrap();
    write_now(
        &mut tx,
        &m,
        std::slice::from_ref(&x.agent),
        &Stamp::unknown(WakeOrigin::HumanPost),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    assert!(x.wakes(&m).await.is_empty());

    x.wake(&m, "mention", &Stamp::unknown(WakeOrigin::AgentCall))
        .await;
    assert_eq!(
        x.wakes(&m).await,
        [("mention".into(), "agent_call".into(), None)]
    );
    x.wake(
        &m,
        "team_delegated",
        &Stamp::unknown(WakeOrigin::Delegation),
    )
    .await;
    let rows = x.wakes(&m).await;
    for (reason, origin, _) in &rows {
        assert_eq!(
            reason == "team_delegated",
            origin == "delegation",
            "{rows:?}"
        );
    }
    assert!(rows.iter().any(|r| r.1 == "delegation"), "{rows:?}");
}

/// 임대 — 원인 글의 깨움이 모두 같은 일을 가리킬 때만 잇는다. 그 턴의 일은 그 원인 글로 받은 살아 있는 임대에서만 읽힌다.
#[tokio::test]
async fn work_follows_only_when_it_is_one() {
    let Some(x) = world().await else { return };
    wake_origin::enable();
    let (a, b) = (x.work().await, x.work().await);

    let one = x.message().await;
    x.wake(&one, "mention", &linked(WakeOrigin::AgentCall, &a))
        .await;
    let (l1, w1) = x.lease(&one).await;
    assert_eq!(w1.as_deref(), Some(a.as_str()));
    assert_eq!(x.turn(&one).await.as_deref(), Some(a.as_str()));

    // 원인 글이 없거나, 그 원인으로 받은 살아 있는 임대가 없으면 모른다.
    let other = x.message().await;
    assert_eq!(x.turn(&other).await, None);
    let mut c = x.w.acquire().await.unwrap();
    assert_eq!(turn_work(&mut c, &x.agent, None).await, None);
    assert_eq!(turn_work(&mut c, &x.agent, Some("nope")).await, None);
    assert_eq!(turn_work(&mut c, &x.human, Some(&one)).await, None);
    drop(c);

    // 일을 모르는 깨움 → 빈 임대. 옛 `work_id` 가 차 있어도 옮기지 않는다.
    x.wake(&other, "mention", &Stamp::unknown(WakeOrigin::HumanPost))
        .await;
    sqlx::query("update wake set work_id = $2::uuid where message_id = $1::uuid")
        .bind(&other)
        .bind(&a)
        .execute(&x.admin)
        .await
        .unwrap();
    let (l2, w2) = x.lease(&other).await;
    assert_eq!(w2, None);
    // 다른 스레드에서 모르는 턴이 나란히 돌아도 부른 턴의 일은 그대로다. 모르는 턴은 옆 턴의 일로 채우지 않는다.
    assert_eq!(x.turn(&one).await.as_deref(), Some(a.as_str()));
    assert_eq!(x.turn(&other).await, None);
    x.end(&l2).await;
    assert_eq!(x.turn(&one).await.as_deref(), Some(a.as_str()));

    // 나란히 도는 턴의 일이 달라도 저마다 제 일이다.
    let diff = x.message().await;
    x.wake(&diff, "mention", &linked(WakeOrigin::AgentCall, &b))
        .await;
    let (l3, w3) = x.lease(&diff).await;
    assert_eq!(w3.as_deref(), Some(b.as_str()));
    assert_eq!(x.turn(&one).await.as_deref(), Some(a.as_str()));
    assert_eq!(x.turn(&diff).await.as_deref(), Some(b.as_str()));
    x.end(&l3).await;
    // 끝난 턴은 아직 도는 옆 턴의 일을 받지 않는다.
    assert_eq!(x.turn(&diff).await, None);

    // 한 글에 깨움이 둘 — 일이 갈리거나 하나가 비면 임대는 빈다.
    for second in [
        linked(WakeOrigin::DelegationDone, &b),
        Stamp::unknown(WakeOrigin::DelegationDone),
    ] {
        let mixed = x.message().await;
        x.wake(&mixed, "mention", &linked(WakeOrigin::AgentCall, &a))
            .await;
        x.wake(&mixed, "delegation_done", &second).await;
        assert_eq!(x.wakes(&mixed).await.len(), 2);
        let (l, w) = x.lease(&mixed).await;
        assert_eq!(w, None);
        x.end(&l).await;
    }

    // 만료된 임대도, 끝난 임대도 읽지 않는다.
    for (sql, want) in [
        (
            "update secret_turn_lease set expires_at = now() - interval '1 second' where id = $1::uuid",
            None,
        ),
        (
            "update secret_turn_lease set expires_at = now() + interval '5 minutes' where id = $1::uuid",
            Some(a.as_str()),
        ),
    ] {
        sqlx::query(sql).bind(&l1).execute(&x.admin).await.unwrap();
        assert_eq!(x.turn(&one).await.as_deref(), want);
    }
    x.end(&l1).await;
    assert_eq!(x.turn(&one).await, None);
}

/// 예약 — 어느 갈래든 걸 때 적어 둔 일을 잇는다. 갈래는 줄의 표지로 가른다.
#[tokio::test]
async fn reservations_carry_their_kind_and_work() {
    let Some(x) = world().await else { return };
    wake_origin::enable();
    let a = x.work().await;
    for (meta, want) in [
        (r#"{"wake":{"reason":"x"}}"#, WakeOrigin::Scheduled),
        (r#"{"wake":{"loop":true}}"#, WakeOrigin::ObjectiveLoop),
        (r#"{"wake":{"quotaWait":{}}}"#, WakeOrigin::QuotaWait),
        (r#"{"wake":{},"switchTrial":{}}"#, WakeOrigin::SwitchTrial),
    ] {
        for scoped in [false, true] {
            let line = x.message().await;
            sqlx::query("update message set meta = $2::jsonb where id = $1::uuid")
                .bind(&line)
                .bind(meta)
                .execute(&x.admin)
                .await
                .unwrap();
            let mut q = sqlx::query_scalar::<_, String>(reserve_sql(scoped, true))
                .bind(&x.agent)
                .bind(&x.ch)
                .bind(&line)
                .bind("2030-01-01T00:00:00Z");
            if scoped {
                q = q.bind("k");
            }
            let id = q.bind(&a).fetch_one(&x.admin).await.unwrap();
            let mut c = x.w.acquire().await.unwrap();
            let got = reservation(&mut c, &id, &line).await.unwrap();
            assert_eq!(got, Stamp::for_test(want, Some(a.as_str())), "{meta}");
        }
    }
}

impl World {
    /// 그 글의 깨움이 가리키는 뿌리 일 — (일, 시킨 사람, 담당, 만들 때 소유자).
    async fn root_of(&self, msg: &str) -> Option<(String, String, String, Option<String>)> {
        sqlx::query_as(
            "select k.id::text, k.requester_account_id::text, k.assignee_account_id::text, k.assignee_owner_id::text \
               from wake w join auth_work k on k.id = w.auth_work_id and k.root_id = k.id and k.parent_id is null \
                 and k.source_message_id = w.message_id and k.assignee_account_id = w.account_id \
              where w.message_id = $1::uuid",
        )
        .bind(msg)
        .fetch_optional(&self.admin)
        .await
        .unwrap()
    }

    async fn roots(&self, msg: &str, author: &str) {
        let mut tx = self.w.begin().await.unwrap();
        wake_origin::open_roots(&mut tx, msg, author).await;
        tx.commit().await.unwrap();
    }

    /// 그 일로 도는 턴이 세운 카드(열린 채).
    async fn card(&self) -> String {
        text(
            &self.admin,
            "insert into message(channel_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, 'q', 'user', '{\"kind\":\"ask\",\"ask\":{\"options\":[]}}'::jsonb) returning id::text",
            &[&self.ch, &self.agent],
        )
        .await
    }

    async fn answered(&self, card: &str, asker: &str, actor: &str) -> Option<String> {
        let mut c = self.w.acquire().await.unwrap();
        let s = wake_origin::card_answer(&mut c, card, asker, actor).await;
        assert_eq!(s.origin(), WakeOrigin::AskAnswered);
        s.work().map(str::to_owned)
    }
}

/// 뿌리 일은 사람이 쓴 보통 글의 깨움에서만 선다(좁은 쓰기 역할로) — 고친 글·서버 줄·예약 글·자동화·남의 이름·꺼진 계정은 비운다.
#[tokio::test]
async fn roots_open_only_for_a_persons_own_post() {
    let Some(x) = world().await else { return };
    let off = x.message().await;
    x.wake(&off, "mention", &Stamp::unknown(WakeOrigin::HumanPost))
        .await;
    // 켜지지 않았으면 아무것도 하지 않는다.
    x.roots(&off, &x.human).await;
    assert_eq!(x.root_of(&off).await, None);
    wake_origin::enable();

    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&x.agent)
    .bind(&x.human)
    .execute(&x.admin)
    .await
    .unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for origin in WakeOrigin::ALL {
        let m = x.message().await;
        x.wake(&m, "mention", &Stamp::unknown(*origin)).await;
        x.roots(&m, &x.human).await;
        let got = x.root_of(&m).await;
        let person = matches!(origin, WakeOrigin::HumanPost | WakeOrigin::HumanReply);
        assert_eq!(got.is_some(), person, "{origin:?}");
        if let Some((id, who, agent, owner)) = got {
            assert_eq!((&who, &agent), (&x.human, &x.agent));
            assert_eq!(owner.as_ref(), Some(&x.human));
            assert!(seen.insert(id), "each post opens its own root");
            // 되풀이해도 하나다.
            x.roots(&m, &x.human).await;
            let n: i64 = sqlx::query_scalar(
                "select count(*) from auth_work where source_message_id = $1::uuid",
            )
            .bind(&m)
            .fetch_one(&x.admin)
            .await
            .unwrap();
            assert_eq!(n, 1);
        }
    }

    // 출처가 사람 글로 적혔어도 글 행이 아니라고 말하면 세우지 않는다.
    for spoil in [
        "update message set kind = 'system' where id = $1::uuid",
        "update message set deleted_at = now() where id = $1::uuid",
        "update message set meta = '{\"automation\":{}}'::jsonb where id = $1::uuid",
        "update message set meta = '{\"uiAction\":{}}'::jsonb where id = $1::uuid",
        "update message set author_id = (select id from account where handle = 'wo-agent') where id = $1::uuid",
        "update account set disabled_at = now() where id = (select author_id from message where id = $1::uuid)",
    ] {
        let m = x.message().await;
        x.wake(&m, "mention", &Stamp::unknown(WakeOrigin::HumanPost))
            .await;
        sqlx::query(spoil).bind(&m).execute(&x.admin).await.unwrap();
        x.roots(&m, &x.human).await;
        assert_eq!(x.root_of(&m).await, None, "{spoil}");
        // 깨움은 남는다.
        assert_eq!(x.wakes(&m).await.len(), 1, "{spoil}");
    }
}

/// 카드 답 — 카드를 세운 턴의 뿌리를 시킨 사람의 답만 그 일을 잇는다(좁은 쓰기 역할로).
#[tokio::test]
async fn a_card_answer_follows_only_the_person_who_asked() {
    let Some(x) = world().await else { return };
    wake_origin::enable();
    let other = text(
        &x.admin,
        "insert into account(handle, display_name, kind, login_id) values ('wo-other', 'o', 'human', 'wo-other') returning id::text",
        &[],
    )
    .await;
    let m = x.message().await;
    x.wake(&m, "mention", &Stamp::unknown(WakeOrigin::HumanPost))
        .await;
    x.roots(&m, &x.human).await;
    let root = x.root_of(&m).await.unwrap().0;
    let (lease, work) = x.lease(&m).await;
    assert_eq!(work.as_deref(), Some(root.as_str()));

    let note = async |card: &str, cause: Option<&str>| {
        let mut tx = x.w.begin().await.unwrap();
        wake_origin::note_card(&mut tx, card, &x.agent, cause).await;
        tx.commit().await.unwrap();
    };
    let card = x.card().await;
    // 아직 적지 않은 카드는 모른다.
    assert_eq!(x.answered(&card, &x.agent, &x.human).await, None);
    note(&card, None).await;
    assert_eq!(x.answered(&card, &x.agent, &x.human).await, None);
    note(&card, Some(&m)).await;
    assert_eq!(x.answered(&card, &x.agent, &x.human).await, Some(root));
    // 다른 사람·빈 행위자·카드를 세운 쪽이 아닌 계정.
    for (asker, actor) in [
        (&x.agent, other.as_str()),
        (&x.agent, x.agent.as_str()),
        (&x.agent, ""),
        (&other, x.human.as_str()),
    ] {
        assert_eq!(x.answered(&card, asker, actor).await, None);
    }
    // 카드가 아닌 글에는 적지 않는다.
    let plain = x.message().await;
    note(&plain, Some(&m)).await;
    // 끝난 턴은 카드에 일을 적지 못한다.
    x.end(&lease).await;
    let late = x.card().await;
    note(&late, Some(&m)).await;
    let n: i64 = sqlx::query_scalar("select count(*) from auth_work_card")
        .fetch_one(&x.admin)
        .await
        .unwrap();
    assert_eq!(n, 1);
    // 가리키는 일이 없으면 닫힌다.
    sqlx::query("delete from auth_work")
        .execute(&x.admin)
        .await
        .unwrap();
    assert_eq!(x.answered(&card, &x.agent, &x.human).await, None);
}
