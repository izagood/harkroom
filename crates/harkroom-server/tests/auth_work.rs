//! 사람 글과 카드 답이 권한용 일(`auth_work`, 281)로 갈리는지를 **실제 길로** 본다: 사람 글은 `POST /channels/{id}/messages`, 카드는
//! MCP `message.ask`, 답은 카드 답 길. A 의 스레드에서 B 가 부른 턴, 인용·링크가 든 B 의 글, B 가 답한 A 의 카드는 A 의 일이 되지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::ask::answer_with_option;
use harkroom_server::core::auth_work_shadow::{self, MergeFacts, Seen};
use harkroom_server::core::card_work;
use harkroom_server::core::lease_work_gap;
use harkroom_server::core::mcp::message_ask::answer_plain;
use harkroom_server::core::mcp::msg_post::{
    answer as answer_message, answer_call, answer_fail, answer_report,
};
use harkroom_server::core::mcp::writes::{CLOSE_ITEMS_SQL, delegation_close};
use harkroom_server::core::msg_post::{PostState, RestState, routes};
use harkroom_server::core::report_ack;
use harkroom_server::core::turn_lease::{Issue, issue};
use harkroom_server::core::turn_settle::settle_canceled_turn;
use harkroom_server::core::wake_origin::{self, Reminder, Stamp, StopVia, Unmarked, turn_work};
use harkroom_server::loops::delegation_deadline::sweep;
use serde_json::{Value, json};
use sqlx::PgPool;

mod common;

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
    for sql in [
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'community', $2::uuid)",
        "insert into agent_presence(account_id, expires_at) select $1::uuid, now() + interval '5 minutes' where $2::uuid is not null",
    ] {
        sqlx::query(sql)
            .bind(&a.id)
            .bind(&owner.id)
            .execute(pool)
            .await
            .unwrap();
    }
    a
}

async fn session(pool: &PgPool, account: &str, token: &str) -> String {
    sqlx::query(
        "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '10 days')",
    )
    .bind(harkroom_server::auth::hash_token(token))
    .bind(account)
    .execute(pool)
    .await
    .unwrap();
    format!("Bearer {token}")
}

struct World {
    pool: PgPool,
    st: PostState,
    base: String,
    operator: String,
    ch: String,
    bot: Account,
    /// (계정, 세션).
    a: (Account, String),
    b: (Account, String),
}

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    wake_origin::enable();
    wake_origin::enable_watch();
    // 틀 DB 의 마이그레이션은 방금 돌았다 — 시험이 만드는 일이 「너무 오래된 일」이 되지 않게 한참 전으로 옮긴다.
    sqlx::query("update schema_migration_run set ended_at = ended_at - interval '1 day' where name = '287_auth_work_cancel_reach.sql'")
        .execute(&pool)
        .await
        .unwrap();
    let a = mk(&pool, "aw-a", "human").await;
    let b = mk(&pool, "aw-b", "human").await;
    let bot = agent(&pool, "aw-bot", &a).await;
    agent(&pool, "aw-second", &a).await;
    let sa = session(&pool, &a.id, "aw-a-session").await;
    let sb = session(&pool, &b.id, "aw-b-session").await;
    let operator = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'aw', md5(random()::text)) returning id::text",
    )
    .bind(&a.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let ch = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('aw', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&a.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let state = || PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let rest = routes(
        RestState {
            post: state(),
            models: false,
            // 링크가 든 글은 글 승인 판정까지 할 수 있을 때만 이 라우트가 맡는다.
            chat_decide: true,
            chat: Some(harkroom_server::core::ask::AskState {
                read: pool.clone(),
                write: pool.clone(),
                deny: Some(pool.clone()),
                approve: Some(pool.clone()),
                owner_notice: Some(state()),
            }),
        },
        harkroom_server::auth::AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        },
        std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let base = format!("http://{}", common::serve(rest.router).await);
    let st = state();
    Some(World {
        pool,
        st,
        base,
        operator,
        ch,
        bot,
        a: (a, sa),
        b: (b, sb),
    })
}

/// (일, 시킨 사람, 글, 뿌리인가).
type Work = (String, String, String, bool);

impl World {
    async fn say(&self, who: &(Account, String), root: Option<&str>, body: &str) -> String {
        let mut v = json!({ "body": body });
        if let Some(r) = root {
            v["threadRootId"] = json!(r);
        }
        let (s, _, b) = common::send(
            &self.base,
            axum::http::Method::POST,
            &format!("/channels/{}/messages", self.ch),
            &[
                ("authorization", who.1.as_str()),
                ("content-type", "application/json"),
            ],
            &v.to_string(),
        )
        .await;
        assert_eq!(s.as_u16(), 201, "{b}");
        serde_json::from_str::<Value>(&b).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// 그 글이 `agent` 에게 낸 깨움이 가리키는 일. 깨움이 없으면 실패한다.
    async fn work(&self, msg: &str, agent: &str) -> Option<Work> {
        let row: (Option<String>, Option<String>, Option<String>, Option<bool>) = sqlx::query_as(
            "select k.id::text, k.requester_account_id::text, k.source_message_id::text, k.root_id = k.id \
               from wake w left join auth_work k on k.id = w.auth_work_id \
              where w.message_id = $1::uuid and w.account_id = $2::uuid and w.state <> 'canceled'",
        )
        .bind(msg)
        .bind(agent)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        Some((row.0?, row.1?, row.2?, row.3?))
    }

    /// 임대를 받는다. 도구 허락을 일로 찾을 때는 러너처럼 허락을 먼저 읽고, 임대를 받은 뒤에 읽은 것과 같은지도 본다.
    async fn lease(&self, msg: &str) -> String {
        self.issued(&self.bot, msg).await
    }

    async fn issued(&self, who: &Account, msg: &str) -> String {
        let ch: String =
            sqlx::query_scalar("select channel_id::text from message where id = $1::uuid")
                .bind(msg)
                .fetch_one(&self.pool)
                .await
                .unwrap();
        let on = harkroom_server::core::tool_work_judge::on();
        let before = match on {
            true => Some(self.allows(who, msg, &ch).await),
            false => None,
        };
        let l = match issue(&self.pool, &who.id, &self.operator, msg, None)
            .await
            .unwrap()
        {
            Issue::Ok(l) => l.lease_id,
            other => panic!("no lease: {other:?}"),
        };
        if let Some(b) = before {
            assert_eq!(
                b,
                self.allows(who, msg, &ch).await,
                "before and after the lease"
            );
        }
        l
    }

    async fn end(&self, lease: &str) {
        sqlx::query("update secret_turn_lease set ended_at = now() where id = $1::uuid")
            .bind(lease)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// 지금 도는 턴이 부름·예약에 적을 일.
    async fn turn(&self, cause: &str) -> Option<String> {
        let mut c = self.pool.acquire().await.unwrap();
        turn_work(&mut c, &self.bot.id, Some(cause)).await
    }

    /// `cause` 로 도는 턴이 MCP 로 세운 카드.
    async fn ask(&self, root: &str, cause: &str) -> String {
        let args = json!({ "channelId": self.ch, "threadRootId": root, "body": "which?",
            "options": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }] });
        let out = answer_plain(
            &self.pool,
            Some(&self.st),
            &self.bot,
            &args,
            Some(cause),
            None,
            true,
        )
        .await
        .expect("card not posted");
        assert!(!out.contains("isError\":true"), "{out}");
        sqlx::query_scalar(
            "select id::text from message where author_id = $1::uuid and meta ? 'ask' order by seq desc limit 1",
        )
        .bind(&self.bot.id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn answer(&self, card: &str, actor: &str) {
        let mut c = self.pool.acquire().await.unwrap();
        assert!(
            answer_with_option(&self.pool, &mut c, card, actor, "a")
                .await
                .unwrap()
        );
    }
}

/// A 의 스레드에서 누가 부르든 글쓴이가 뿌리를 시킨 사람이다 — 인용·링크가 있어도, 작업 판이 있던 일에 붙였어도.
#[tokio::test]
async fn another_persons_post_is_its_own_root() {
    let Some(x) = world().await else { return };
    let bot = x.bot.id.clone();
    let head = x.say(&x.a, None, "@aw-bot please start").await;
    let first = x.work(&head, &bot).await.expect("A's root");
    assert_eq!(
        (&first.1, &first.2, first.3),
        (&x.a.0.id, &head, true),
        "{first:?}"
    );
    // 작업 판에는 그 스레드의 열린 일이 이미 있다(다른 사람의 글을 여기에 붙이는 쪽이 기본이다).
    sqlx::query(
        "with n as (select gen_random_uuid() as id) \
         insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id) \
         select n.id, $1::uuid, $2::uuid, n.id, $3::uuid from n",
    )
    .bind(&x.ch)
    .bind(&head)
    .bind(&bot)
    .execute(&x.pool)
    .await
    .unwrap();

    let mut ids = vec![first.0.clone()];
    for body in [
        "@aw-bot do mine too".to_owned(),
        format!("@aw-bot about this harkroom://message/{head}"),
        "> please start\n\n@aw-bot go on".to_owned(),
    ] {
        let m = x.say(&x.b, Some(&head), &body).await;
        let w = x.work(&m, &bot).await.expect("B's root");
        assert_eq!((&w.1, &w.2, w.3), (&x.b.0.id, &m, true), "{body}");
        assert!(!ids.contains(&w.0), "{body}");
        ids.push(w.0.clone());
        // 그 글로 도는 턴과, 그 턴이 부르거나 예약하는 것도 B 의 일이다.
        let l = x.lease(&m).await;
        assert_eq!(x.turn(&m).await, Some(w.0.clone()));
        let args = json!({ "channelId": x.ch, "threadRootId": head, "body": "fyi",
            "to": ["aw-second"], "expect": "none" });
        let out = answer_call(&x.st, &x.bot, &args, Some(&m), None, true, true)
            .await
            .unwrap();
        let called: Option<String> = sqlx::query_scalar(
            "select w.auth_work_id::text from wake w join account a on a.id = w.account_id \
              where a.handle = 'aw-second' order by w.created_at desc limit 1",
        )
        .fetch_one(&x.pool)
        .await
        .unwrap_or_else(|e| panic!("{e}: {out}"));
        assert_eq!(called, Some(w.0));
        x.end(&l).await;
    }
    // A 의 다음 글도 A 의 일이다.
    let again = x.say(&x.a, Some(&head), "@aw-bot thanks, continue").await;
    let w = x.work(&again, &bot).await.expect("A's next root");
    assert_eq!((&w.1, &w.2), (&x.a.0.id, &again));

    // 한 글이 둘을 부르면 담당마다 뿌리가 하나씩이다.
    let both = x.say(&x.a, None, "@aw-bot @aw-second hi").await;
    let owners: Vec<(String, Option<String>)> = sqlx::query_as(
        "select assignee_account_id::text, assignee_owner_id::text from auth_work where source_message_id = $1::uuid",
    )
    .bind(&both)
    .fetch_all(&x.pool)
    .await
    .unwrap();
    assert_eq!(owners.len(), 2);
    assert!(owners.iter().all(|(_, o)| o.as_ref() == Some(&x.a.0.id)));
}

/// A 의 일로 세운 카드 — A 의 답은 그 일을 잇고, B 의 답은 그 턴과 거기서 나갈 것까지 비운다. 깨움은 둘 다 남는다.
#[tokio::test]
async fn a_card_answered_by_someone_else_loses_the_work() {
    let Some(x) = world().await else { return };
    let bot = x.bot.id.clone();
    for (i, by_requester) in [true, false].into_iter().enumerate() {
        let head = x.say(&x.a, None, &format!("@aw-bot job {i}")).await;
        let root = x.work(&head, &bot).await.unwrap().0;
        let l = x.lease(&head).await;
        let card = x.ask(&head, &head).await;
        x.end(&l).await;
        let actor = if by_requester { &x.a.0.id } else { &x.b.0.id };
        x.answer(&card, actor).await;

        let got = x.work(&card, &bot).await.map(|w| w.0);
        assert_eq!(got, by_requester.then(|| root.clone()));
        let origin: String =
            sqlx::query_scalar("select origin from wake where message_id = $1::uuid")
                .bind(&card)
                .fetch_one(&x.pool)
                .await
                .unwrap();
        assert_eq!(origin, "ask_answered");
        let l = x.lease(&card).await;
        assert_eq!(x.turn(&card).await, by_requester.then_some(root));
        // 그 턴이 또 세운 카드도 같은 값을 잇는다 — 비었으면 A 가 답해도 되살아나지 않는다.
        let next = x.ask(&head, &card).await;
        x.end(&l).await;
        x.answer(&next, &x.a.0.id).await;
        assert_eq!(x.work(&next, &bot).await.is_some(), by_requester);
    }
}

/// 위임 사슬(282) 도우미 — 어느 에이전트로든 턴을 돌린다.
impl World {
    async fn agent_named(&self, handle: &str) -> Account {
        let id: String = sqlx::query_scalar("select id::text from account where handle = $1")
            .bind(handle)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        Account {
            id,
            handle: handle.into(),
            display_name: handle.into(),
            ..self.bot.clone()
        }
    }

    async fn lease_of(&self, who: &Account, msg: &str) -> String {
        self.issued(who, msg).await
    }

    async fn turn_of(&self, who: &Account, cause: &str) -> Option<String> {
        let mut c = self.pool.acquire().await.unwrap();
        turn_work(&mut c, &who.id, Some(cause)).await
    }

    /// `who` 가 원인 글 `cause` 로 도는 턴에서 `to` 를 부른다 — 부른 글 id.
    async fn call(
        &self,
        who: &Account,
        cause: Option<&str>,
        ch: &str,
        root: &str,
        to: &str,
        expect: &str,
    ) -> String {
        let args = json!({ "channelId": ch, "threadRootId": root, "body": "please",
            "to": [to], "expect": expect });
        let out = answer_call(&self.st, who, &args, cause, None, true, true)
            .await
            .expect("call not posted");
        self.last_post(who, root, &out).await
    }

    async fn report(&self, who: &Account, cause: &str, ch: &str, root: &str) -> String {
        let args =
            json!({ "channelId": ch, "threadRootId": root, "body": "done", "checks": ["ok"] });
        let out = answer_report(&self.st, who, &args, Some(cause), None, true)
            .await
            .expect("report not posted");
        self.last_post(who, root, &out).await
    }

    async fn last_post(&self, who: &Account, root: &str, out: &str) -> String {
        sqlx::query_scalar(
            "select id::text from message where author_id = $1::uuid and thread_root_id = $2::uuid order by seq desc limit 1",
        )
        .bind(&who.id)
        .bind(root)
        .fetch_one(&self.pool)
        .await
        .unwrap_or_else(|e| panic!("{e}: {out}"))
    }

    /// 그 글이 그 사유로 낸 깨움의 일. 깨움이 없으면 실패한다.
    async fn stamped(&self, msg: &str, who: &Account, reason: &str) -> Option<String> {
        sqlx::query_scalar(
            "select auth_work_id::text from wake where message_id = $1::uuid and account_id = $2::uuid \
                and reason = $3 and state <> 'canceled'",
        )
        .bind(msg)
        .bind(&who.id)
        .bind(reason)
        .fetch_one(&self.pool)
        .await
        .unwrap_or_else(|e| panic!("no {reason} wake: {e}"))
    }

    /// (부모, 뿌리, 시킨 사람, 채널, 담당, 담당의 소유자).
    async fn child(&self, id: &str) -> Vec<Option<String>> {
        sqlx::query_scalar(
            "select array[parent_id, root_id, requester_account_id, channel_id, assignee_account_id, \
                          assignee_owner_id]::text[] from auth_work where id = $1::uuid",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn delegation_of(&self, msg: &str) -> String {
        sqlx::query_scalar("select id::text from team_delegation where message_id = $1::uuid")
            .bind(msg)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// A → bot → (다른 채널) second → third(다른 소유자). 하위 일은 넘긴 턴의 일 아래에 서고, 보고는 넘긴 쪽 자신의 일로 돌아간다.
#[tokio::test]
async fn a_delegation_hangs_under_the_turn_that_made_it() {
    let Some(x) = world().await else { return };
    let (a, b) = (x.a.0.id.clone(), x.b.0.id.clone());
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.b.0).await;
    let other: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('aw-other', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&a)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let there: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, kind, body) values ($1::uuid, $2::uuid, 'user', 'other thread') returning id::text",
    )
    .bind(&other)
    .bind(&a)
    .fetch_one(&x.pool)
    .await
    .unwrap();

    let head = x.say(&x.a, None, "@aw-bot start").await;
    let root = x.work(&head, &x.bot.id).await.unwrap().0;
    let l = x.lease(&head).await;
    let m1 = x
        .call(&x.bot, Some(&head), &other, &there, "aw-second", "report")
        .await;
    x.end(&l).await;
    let c1 = x
        .stamped(&m1, &second, "team_delegated")
        .await
        .expect("child");
    let some = |s: &str| Some(s.to_owned());
    assert_eq!(
        x.child(&c1).await,
        [
            some(&root),
            some(&root),
            some(&a),
            some(&other),
            some(&second.id),
            some(&a)
        ]
    );

    // 손자 — 부모는 하위 일, 뿌리·시킨 사람은 그대로, 담당의 소유자는 만들 때의 값.
    let l = x.lease_of(&second, &m1).await;
    assert_eq!(x.turn_of(&second, &m1).await, Some(c1.clone()));
    let m2 = x
        .call(&second, Some(&m1), &other, &there, "aw-third", "report")
        .await;
    let c2 = x
        .stamped(&m2, &third, "team_delegated")
        .await
        .expect("grandchild");
    assert_eq!(
        x.child(&c2).await,
        [
            some(&c1),
            some(&root),
            some(&a),
            some(&other),
            some(&third.id),
            some(&b)
        ]
    );
    x.end(&l).await;

    // 보고 — 저마다 자기 일로 돌아간다. 담당의 일(c2)이 넘어오지 않는다.
    let l = x.lease_of(&third, &m2).await;
    x.report(&third, &m2, &other, &there).await;
    x.end(&l).await;
    assert_eq!(
        x.stamped(&m2, &second, "delegation_done").await,
        Some(c1.clone())
    );
    let l = x.lease_of(&second, &m2).await;
    assert_eq!(x.turn_of(&second, &m2).await, Some(c1));
    x.report(&second, &m2, &other, &there).await;
    x.end(&l).await;
    assert_eq!(
        x.stamped(&m1, &x.bot, "delegation_done").await,
        Some(root.clone())
    );
    let l = x.lease_of(&x.bot, &m1).await;
    assert_eq!(x.turn_of(&x.bot, &m1).await, Some(root));
    x.end(&l).await;
}

/// 넘긴 턴의 일을 모르면 하위 일도 보고 뒤도 빈다. 그 스레드에 열린 일이 있어도 고르지 않고, 깨움은 남는다.
#[tokio::test]
async fn an_unknown_parent_leaves_the_chain_empty() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let head = x.say(&x.a, None, "@aw-bot start").await;
    assert!(x.work(&head, &x.bot.id).await.is_some());
    // 원인 없음, 그리고 원인은 있으나 살아 있는 임대가 없음.
    for cause in [None, Some(head.as_str())] {
        let m = x
            .call(&x.bot, cause, &x.ch, &head, "aw-second", "report")
            .await;
        assert_eq!(x.stamped(&m, &second, "team_delegated").await, None);
        let l = x.lease_of(&second, &m).await;
        x.report(&second, &m, &x.ch, &head).await;
        x.end(&l).await;
        assert_eq!(x.stamped(&m, &x.bot, "delegation_done").await, None);
    }
    let n: i64 = sqlx::query_scalar("select count(*) from auth_work where parent_id is not null")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

/// 옆에서 도는 턴 — 다른 스레드의 빈 턴·다른 일의 턴, 같은 스레드에서 겹친 턴이 있어도 부른 턴의 일이 위임 → 결말 → 다음 위임까지
/// 이어진다. 빈 턴이 건 위임은 옆 턴의 일로 채워지지 않는다.
#[tokio::test]
async fn turns_running_beside_do_not_change_the_work() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l) = x.started(&x.a, None).await;
    // 같은 스레드에서 B 가 부른 턴, 다른 스레드의 다른 일, 다른 스레드의 빈 턴. 끝까지 돈다.
    let (same, by_b, _) = x.started(&x.b, Some(&head)).await;
    let (apart, elsewhere, _) = x.started(&x.a, None).await;
    let (blank, _, bl) = x.started(&x.a, None).await;
    x.run(
        "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
        &[&bl],
    )
    .await;
    for (cause, want) in [
        (&head, Some(&root)),
        (&same, Some(&by_b)),
        (&apart, Some(&elsewhere)),
        (&blank, None),
    ] {
        assert_eq!(x.turn(cause).await.as_ref(), want);
    }

    let parent = async |call: &str| {
        let c = x.stamped(call, &second, "team_delegated").await?;
        x.child(&c).await[0].clone()
    };
    let m1 = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    assert_eq!(parent(&m1).await.as_ref(), Some(&root));
    // 담당에게도 빈 턴이 나란히 돈다.
    let from_blank = x
        .call(&x.bot, Some(&blank), &x.ch, &blank, "aw-second", "report")
        .await;
    assert_eq!(parent(&from_blank).await, None);
    x.lease_of(&second, &from_blank).await;
    let l = x.lease_of(&second, &m1).await;
    x.report(&second, &m1, &x.ch, &head).await;
    x.end(&l).await;
    assert_eq!(
        x.stamped(&m1, &x.bot, "delegation_done").await.as_ref(),
        Some(&root)
    );
    // 결말로 깬 턴의 다음 위임.
    let l = x.lease(&m1).await;
    let m2 = x
        .call(&x.bot, Some(&m1), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    assert_eq!(parent(&m2).await.as_ref(), Some(&root));
    // 맞는 임대가 끝난 원인 글이면 옆 턴이 살아 있어도 빈다.
    let late = x
        .call(&x.bot, Some(&m1), &x.ch, &head, "aw-second", "report")
        .await;
    assert_eq!(parent(&late).await, None);
}

/// 한도로 멈춘 턴도 제 임대만 본다 — 옆에서 도는 턴이 비었거나 다른 일이어도 그대로이고, 빈 턴·모르는 원인·다른 스레드는 빈다.
#[tokio::test]
async fn a_stopped_turn_keeps_its_work_beside_others() {
    let Some(x) = world().await else { return };
    let (head, work, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let (other, _, _) = x.started(&x.a, None).await;
    let (blank, _, bl) = x.started(&x.a, None).await;
    x.run(
        "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
        &[&bl],
    )
    .await;
    let unknown = x.say(&x.a, Some(&head), "no turn").await;
    let mut c = x.pool.acquire().await.unwrap();
    for (cause, thread, want) in [
        (Some(&head), &head, Some(&work)),
        (Some(&head), &other, None),
        (Some(&blank), &blank, None),
        (Some(&unknown), &head, None),
        (None, &head, None),
    ] {
        let got =
            wake_origin::stopped_work(&mut c, &x.bot.id, cause.map(String::as_str), thread).await;
        assert_eq!(got.as_ref(), want, "{cause:?}");
    }
    drop(c);
    // 끝난 지 10분이 넘으면 읽지 않는다.
    x.run(
        "update secret_turn_lease set ended_at = now() - interval '11 minutes' where id = $1::uuid",
        &[&l],
    )
    .await;
    let mut c = x.pool.acquire().await.unwrap();
    let got = wake_origin::stopped_work(&mut c, &x.bot.id, Some(&head), &head).await;
    assert_eq!(got, None);
}

/// 한도 실패의 `mentionId` 인자는 턴 표지 없이 러너가 스스로 올린 글에서만 원인 글로 쓴다 — 부른 글이 없는 턴이 적으면 일은 빈다.
#[tokio::test]
async fn a_turn_without_a_cause_cannot_name_one() {
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — nextest 는 시험마다 프로세스가 따로다.
    unsafe { std::env::set_var("HARKROOM_QUOTA_WAIT", "on") };
    let Some(x) = world().await else { return };
    for (turn, named) in [
        (Some("00000000-0000-4000-8000-000000000003"), false),
        (None, true),
    ] {
        let (head, work, l) = x.started(&x.a, None).await;
        x.end(&l).await;
        let fail = json!({ "channelId": x.ch, "threadRootId": head, "body": "limit", "retryable": true,
            "waitUntil": "2999-01-01T00:00:00+09:00", "mentionId": head });
        answer_fail(&x.st, &x.bot, &fail, None, turn, true)
            .await
            .expect("failure post");
        let want = if named { work.as_str() } else { "-" };
        assert_eq!(x.reserved(&x.bot).await, [want]);
        x.run(
            "update agent_wake set canceled_at = now() where account_id = $1::uuid",
            &[&x.bot.id],
        )
        .await;
    }
}

/// A 의 스레드에서 B 가 부른 턴의 위임은 B 의 것이다 — A 의 위임이 나란히 열려 있어도.
#[tokio::test]
async fn a_delegation_belongs_to_whoever_called_the_turn() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let head = x.say(&x.a, None, "@aw-bot start").await;
    let reply = x.say(&x.b, Some(&head), "@aw-bot mine too").await;
    let mut parents = vec![];
    for (cause, who) in [(&head, &x.a.0.id), (&reply, &x.b.0.id)] {
        let root = x.work(cause, &x.bot.id).await.unwrap().0;
        let l = x.lease(cause).await;
        let m = x
            .call(&x.bot, Some(cause), &x.ch, &head, "aw-second", "report")
            .await;
        x.end(&l).await;
        let c = x.stamped(&m, &second, "team_delegated").await.unwrap();
        let row = x.child(&c).await;
        assert_eq!((row[0].as_ref(), row[2].as_ref()), (Some(&root), Some(who)));
        parents.push((m, root));
    }
    assert_ne!(parents[0].1, parents[1].1);
    // 한 담당의 소식 글은 두 위임에 함께 걸린다 — 일이 갈리므로 비운다. 하나만 남으면 그 일이다.
    let mut c = x.pool.acquire().await.unwrap();
    let news = x.report(&second, &parents[1].0, &x.ch, &head).await;
    let d: Vec<String> = vec![
        x.delegation_of(&parents[0].0).await,
        x.delegation_of(&parents[1].0).await,
    ];
    sqlx::query("update team_delegation_item set outcome = null, closed_reason = null, closed_at = null, closed_by_message_id = null where delegation_id = any($1::uuid[])")
        .bind(&d)
        .execute(&x.pool)
        .await
        .unwrap();
    for id in &d {
        let s = wake_origin::delegation_news(&mut c, &x.bot.id, id, &second.id, &news).await;
        assert_eq!(s.work(), None);
    }
    sqlx::query("update team_delegation_item set outcome = 'canceled', closed_at = now() where delegation_id = $1::uuid")
        .bind(&d[0])
        .execute(&x.pool)
        .await
        .unwrap();
    let s = wake_origin::delegation_news(&mut c, &x.bot.id, &d[1], &second.id, &news).await;
    assert_eq!(s.work(), Some(parents[1].1.as_str()));
    // 담당이 쓰지 않은 글, 위임자가 아닌 계정은 짝이 맞지 않는다.
    for (lead, msg) in [(&x.bot.id, &reply), (&second.id, &news)] {
        let s = wake_origin::delegation_news(&mut c, lead, &d[1], &second.id, msg).await;
        assert_eq!(s.work(), None);
    }
}

/// 담당 자신의 보고만 위임자의 일로 돌아간다 — 짝이 아닌 에이전트의 글, 멈춤으로 닫힌 의무는 아니다.
#[tokio::test]
async fn only_the_delegates_own_report_returns_the_work() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.b.0).await;
    let head = x.say(&x.a, None, "@aw-bot start").await;
    let root = x.work(&head, &x.bot.id).await.unwrap().0;
    let l = x.lease(&head).await;
    let m = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;

    // 남의 보고와 멘션 — 의무를 닫지 않고, 위임자의 일도 주지 않는다.
    x.report(&third, &m, &x.ch, &head).await;
    let hi = x
        .call(&third, Some(&m), &x.ch, &head, "aw-bot", "none")
        .await;
    assert_ne!(
        x.work(&hi, &x.bot.id).await.map(|w| w.0),
        Some(root.clone())
    );
    let done: i64 =
        sqlx::query_scalar("select count(*) from wake where reason = 'delegation_done'")
            .fetch_one(&x.pool)
            .await
            .unwrap();
    assert_eq!(done, 0);

    // 재촉은 서버가 위임 글로 세운다 — 위임자 자신의 일.
    let mut c = x.pool.acquire().await.unwrap();
    let s = wake_origin::delegation_notice(&mut c, &x.bot.id, &m).await;
    assert_eq!(s.work(), Some(root.as_str()));
    let s = wake_origin::delegation_notice(&mut c, &third.id, &m).await;
    assert_eq!(s.work(), None);

    // 결말의 모양마다 — 담당의 글이 닫은 것만.
    let report = x.report(&second, &m, &x.ch, &head).await;
    assert_eq!(
        x.stamped(&m, &x.bot, "delegation_done").await,
        Some(root.clone())
    );
    let d = vec![x.delegation_of(&m).await];
    for (outcome, by, want) in [
        ("reported", Some(&report), true),
        ("failed", Some(&report), true),
        ("closed", Some(&report), true),
        ("closed", None, false),
        ("closed", Some(&hi), false),
        ("canceled", None, false),
        ("canceled", Some(&report), false),
        ("timeout", None, false),
        ("timeout", Some(&report), false),
        ("reported", Some(&hi), false),
    ] {
        sqlx::query(
            "update team_delegation_item set outcome = $2, closed_by_message_id = $3::uuid, \
                    closed_reason = case when $2 = 'closed' then 'delegator_close' end \
              where delegation_id = $1::uuid",
        )
        .bind(&d[0])
        .bind(outcome)
        .bind(by)
        .execute(&x.pool)
        .await
        .unwrap();
        let s = wake_origin::delegation_done(&mut c, &x.bot.id, &d).await;
        assert_eq!(s.work().is_some(), want, "{outcome} {by:?}");
        let s = wake_origin::delegation_done(&mut c, &third.id, &d).await;
        assert_eq!(s.work(), None);
    }
}

/// 둘에게 함께 넘긴 일 — 먼저 보고한 몫이 닫힌 뒤 나머지가 보고해도 위임자는 제 일로 돌아간다. 보고 없이 끝난 몫이 섞이면 비운다.
#[tokio::test]
async fn a_piece_closed_after_its_report_still_returns_the_work() {
    let Some(x) = world().await else { return };
    x.grant(&x.bot).await;
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    for (how, reports, want) in [
        ("left reported", true, true),
        ("acked", true, true),
        ("closed by the delegator", true, true),
        ("closed by the delegator", false, false),
        ("canceled", false, false),
        ("timeout", false, false),
    ] {
        let (head, root, l) = x.started(&x.a, None).await;
        let args = json!({ "channelId": x.ch, "threadRootId": head, "body": "both",
            "to": ["aw-second", "aw-third"], "expect": "report" });
        let out = answer_call(&x.st, &x.bot, &args, Some(&head), None, true, true)
            .await
            .expect("call not posted");
        let m = x.last_post(&x.bot, &head, &out).await;
        x.end(&l).await;
        let d = x.delegation_of(&m).await;
        if reports {
            let l = x.lease_of(&second, &m).await;
            x.report(&second, &m, &x.ch, &head).await;
            x.end(&l).await;
        }
        match how {
            "acked" => {
                let pair = [(d.clone(), second.id.clone())];
                let closed = report_ack::close(&x.pool, &x.bot.id, &pair).await.unwrap();
                assert_eq!(closed, pair);
            }
            "closed by the delegator" => {
                x.run(CLOSE_ITEMS_SQL, &[&x.bot.id, &head, &d, &second.id])
                    .await;
            }
            "canceled" => {
                settle_canceled_turn(&x.pool, &head, &second.id, "").await;
            }
            "timeout" => {
                x.run(
                    "update team_delegation_item set outcome = 'timeout', closed_at = now() \
                      where delegation_id = $1::uuid and delegate_account_id = $2::uuid",
                    &[&d, &second.id],
                )
                .await;
            }
            _ => {}
        }
        let outcome: Option<String> = sqlx::query_scalar(
            "select outcome from team_delegation_item where delegation_id = $1::uuid and delegate_account_id = $2::uuid",
        )
        .bind(&d)
        .bind(&second.id)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        let expected = match how {
            "left reported" => "reported",
            "canceled" | "timeout" => how,
            _ => "closed",
        };
        assert_eq!(outcome.as_deref(), Some(expected), "{how}");

        let l = x.lease_of(&third, &m).await;
        x.report(&third, &m, &x.ch, &head).await;
        x.end(&l).await;
        let got = x.stamped(&m, &x.bot, "delegation_done").await;
        assert_eq!(got, want.then_some(root), "{how}, reports: {reports}");
        let l = x.lease(&m).await;
        let (closed, _) = x.judged(&x.bot, &l).await;
        x.end(&l).await;
        assert_eq!(
            closed,
            (!want).then_some("no_work"),
            "{how}, reports: {reports}"
        );
    }
}

/// 글로 불려 남의 일을 이은 턴은 그 아래에 하위 일을 세우지 못한다 — 세우면 사이에 낀 에이전트가 사슬에서 빠진다.
#[tokio::test]
async fn a_borrowed_work_does_not_grow_children() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.b.0).await;
    let head = x.say(&x.a, None, "@aw-bot start").await;
    let root = x.work(&head, &x.bot.id).await.unwrap().0;
    let l = x.lease(&head).await;
    let hi = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-third", "none")
        .await;
    x.end(&l).await;
    let l = x.lease_of(&third, &hi).await;
    assert_eq!(x.turn_of(&third, &hi).await, Some(root));
    let m = x
        .call(&third, Some(&hi), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    assert_eq!(x.stamped(&m, &second, "team_delegated").await, None);
}

/// 담당이 아닌 턴은 일을 넘기지 않는다 — 부름과 카드의 일이 비고, 깨움은 남는다. 담당의 턴은 그대로 넘긴다.
#[tokio::test]
async fn only_the_assignee_hands_the_work_on() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.b.0).await;
    let head = x.say(&x.a, None, "@aw-bot start").await;
    let root = x.work(&head, &x.bot.id).await.unwrap().0;
    let l = x.lease(&head).await;
    let hi = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-third", "none")
        .await;
    assert_eq!(x.stamped(&hi, &third, "mention").await, Some(root.clone()));
    let own = x.ask(&head, &head).await;
    x.end(&l).await;

    let l = x.lease_of(&third, &hi).await;
    assert_eq!(x.turn_of(&third, &hi).await, Some(root.clone()));
    let back = x
        .call(&third, Some(&hi), &x.ch, &head, "aw-bot", "none")
        .await;
    // 카드에 적힌 일 — 담당이 세운 것은 있고, 담당이 아닌 턴은 적지 못한다.
    let noted = "select count(*) from auth_work_card where message_id = $1::uuid";
    let mut c = x.pool.acquire().await.unwrap();
    for want in [1i64, 0] {
        let n: i64 = sqlx::query_scalar(noted)
            .bind(&own)
            .fetch_one(&mut *c)
            .await
            .unwrap();
        assert_eq!(n, want);
        sqlx::query("delete from auth_work_card where message_id = $1::uuid")
            .bind(&own)
            .execute(&mut *c)
            .await
            .unwrap();
        wake_origin::note_card(&mut c, &own, &third.id, Some(&hi)).await;
    }
    drop(c);
    x.end(&l).await;

    // 깨움은 섰고 일만 비었다. 그 턴과, 거기서 넘긴 일도 빈다.
    assert_eq!(x.stamped(&back, &x.bot, "mention").await, None);
    let l = x.lease(&back).await;
    assert_eq!(x.turn(&back).await, None);
    let m = x
        .call(&x.bot, Some(&back), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    assert_eq!(x.stamped(&m, &second, "team_delegated").await, None);
}

/// 멈췄거나 넘긴 쪽이 닫은 위임의 소식은 위임자의 일로 돌아가지 않는다 — 소식이 대기 중일 때 멈춰도 그렇다. 깨움은 남는다.
#[tokio::test]
async fn news_of_a_stopped_delegation_carries_no_work() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for stop in [false, true] {
        let head = x.say(&x.a, None, "@aw-bot start").await;
        let root = x.work(&head, &x.bot.id).await.unwrap().0;
        let l = x.lease(&head).await;
        let m = x
            .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
            .await;
        x.end(&l).await;
        let d = x.delegation_of(&m).await;
        let news: String = sqlx::query_scalar(
            "insert into message(channel_id, author_id, kind, body, thread_root_id) \
             values ($1::uuid, $2::uuid, 'user', 'half way', $3::uuid) returning id::text",
        )
        .bind(&x.ch)
        .bind(&second.id)
        .bind(&head)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        sqlx::query(
            "update team_delegation_item set update_pending_message_id = $2::uuid, \
                    update_pending_at = now() - interval '2 minutes' where delegation_id = $1::uuid",
        )
        .bind(&d)
        .bind(&news)
        .execute(&x.pool)
        .await
        .unwrap();
        if stop {
            settle_canceled_turn(&x.pool, &head, &second.id, "").await;
        }
        let outcome: Option<String> = sqlx::query_scalar(
            "select outcome from team_delegation_item where delegation_id = $1::uuid",
        )
        .bind(&d)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        assert_eq!(outcome.as_deref(), stop.then_some("canceled"));
        sweep(&x.pool, true).await.unwrap();
        assert_eq!(
            x.stamped(&news, &x.bot, "delegation_update").await,
            (!stop).then(|| root.clone())
        );
        let mut c = x.pool.acquire().await.unwrap();
        for (outcome, want) in [
            (None, true),
            (Some("reported"), true),
            (Some("closed"), false),
            (Some("canceled"), false),
            (Some("failed"), false),
        ] {
            sqlx::query(
                "update team_delegation_item set outcome = $2, closed_at = case when $2 is not null then now() end, \
                        closed_reason = case when $2 = 'closed' then 'delegator_close' end \
                  where delegation_id = $1::uuid",
            )
            .bind(&d)
            .bind(outcome)
            .execute(&x.pool)
            .await
            .unwrap();
            let s = wake_origin::delegation_news(&mut c, &x.bot.id, &d, &second.id, &news).await;
            assert_eq!(s.work().is_some(), want, "{outcome:?}");
        }
    }
}

/// 자기에게 넘긴 조각 — 위임 글 하나에 담당 깨움과 결말 깨움이 함께 붙어도 저마다 제 일로 돈다.
#[tokio::test]
async fn a_piece_for_myself_returns_to_my_own_work() {
    let Some(x) = world().await else { return };
    let head = x.say(&x.a, None, "@aw-bot start").await;
    let root = x.work(&head, &x.bot.id).await.unwrap().0;
    let l = x.lease(&head).await;
    let m = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-bot", "report")
        .await;
    x.end(&l).await;
    let c = x
        .stamped(&m, &x.bot, "team_delegated")
        .await
        .expect("piece");
    assert_eq!(x.child(&c).await[0], Some(root.clone()));
    let l = x.lease(&m).await;
    assert_eq!(x.turn(&m).await, Some(c));
    x.report(&x.bot, &m, &x.ch, &head).await;
    x.end(&l).await;
    let l = x.lease(&m).await;
    assert_eq!(x.turn(&m).await, Some(root));
    x.end(&l).await;
}

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// PR 감시·한도 대기(283) 도우미.
impl World {
    /// 임대 `lease` 로 도는 `who` 의 턴이 스레드 `root` 에 PR 감시를 건다.
    async fn watch(&self, who: &Account, number: i64, root: &str, lease: Option<&str>) -> String {
        harkroom_server::core::mcp::pr_watch::auto_watch_on_queued(
            &self.pool, &who.id, "o/r", number, HEAD, &self.ch, root, lease,
        )
        .await
        .unwrap()
        .expect("감시가 걸린다")
    }

    async fn merged(&self, who: &Account, watch: &str) {
        use harkroom_server::core::pr_watch_status::{Status, report_status};
        let status = Status {
            state: "MERGED".into(),
            head: HEAD.into(),
            ..Status::default()
        };
        report_status(&self.st, &who.id, watch, &status)
            .await
            .unwrap()
            .unwrap();
    }

    /// 그 출처로 `who` 에게 선 깨움들의 일(모름은 `-`) — 정렬해서.
    async fn works_of(&self, who: &Account, origin: &str) -> Vec<String> {
        sqlx::query_scalar(
            "select coalesce(auth_work_id::text, '-') from wake \
              where account_id = $1::uuid and origin = $2 and state <> 'canceled' order by 1",
        )
        .bind(&who.id)
        .bind(origin)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// `who` 가 걸어 둔 예약이 울릴 때 이을 일들(모름은 `-`) — 정렬해서.
    async fn reserved(&self, who: &Account) -> Vec<String> {
        let ids: Vec<(String, String)> = sqlx::query_as(
            "select id::text, message_id::text from agent_wake \
              where account_id = $1::uuid and fired_at is null and canceled_at is null",
        )
        .bind(&who.id)
        .fetch_all(&self.pool)
        .await
        .unwrap();
        let mut c = self.pool.acquire().await.unwrap();
        let mut got = Vec::new();
        for (id, line) in &ids {
            let s = wake_origin::reservation(&mut c, id, line).await.unwrap();
            got.push(s.work().unwrap_or("-").to_owned());
        }
        got.sort();
        got
    }

    /// `who` 가 원인 글 `cause` 로 돌다 사용 한도로 멈췄다 — 새 대기 줄이 섰나.
    async fn stalled(&self, who: &Account, root: &str, cause: &str) -> bool {
        use harkroom_server::core::quota_wait::{Scheduled, Wait, schedule_line};
        let got = schedule_line(
            &self.st,
            &self.ch,
            root,
            &who.id,
            Wait::Until(0),
            Some(cause),
        )
        .await
        .unwrap();
        matches!(got, Scheduled::Posted(_))
    }

    /// 사람 글로 턴 하나 — (글, 일, 임대).
    async fn started(
        &self,
        who: &(Account, String),
        root: Option<&str>,
    ) -> (String, String, String) {
        let m = self.say(who, root, "@aw-bot go").await;
        let w = self.work(&m, &self.bot.id).await.unwrap().0;
        let l = self.lease(&m).await;
        (m, w, l)
    }
}

fn sorted(v: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = v.iter().map(|s| (*s).to_owned()).collect();
    v.sort();
    v
}

/// A 와 B 가 같은 스레드에서 같은 PR 을 감시하면 소식은 사람마다 한 번씩, 저마다 제 일로 온다. 같은 사람이 다시 걸면 늘지 않는다.
#[tokio::test]
async fn one_watch_armed_by_two_people_wakes_once_for_each() {
    let Some(x) = world().await else { return };
    let (head, _, l) = x.started(&x.a, None).await;
    let w = x.watch(&x.bot, 1, &head, Some(&l)).await;
    x.end(&l).await;
    let (_, bs, l) = x.started(&x.b, Some(&head)).await;
    assert_eq!(x.watch(&x.bot, 1, &head, Some(&l)).await, w);
    x.end(&l).await;
    // A 의 새 글은 새 뿌리 일이지만 같은 갈래다 — 나중 일로 바뀔 뿐 줄이 늘지 않는다.
    let (_, a2, l) = x.started(&x.a, Some(&head)).await;
    assert_eq!(x.watch(&x.bot, 1, &head, Some(&l)).await, w);
    x.end(&l).await;
    x.merged(&x.bot, &w).await;
    assert_eq!(x.works_of(&x.bot, "pr_watch").await, sorted(&[&a2, &bs]));
}

/// 이 판 앞에 걸린 감시는 빈 일로 한 번 깬다. 그 위에 B 가 다시 걸어도 앞사람의 몫은 B 의 일이 되지 않는다.
#[tokio::test]
async fn an_older_watch_stays_unknown() {
    let Some(x) = world().await else { return };
    let (head, _, l) = x.started(&x.a, None).await;
    let old = x.watch(&x.bot, 1, &head, Some(&l)).await;
    let rearmed = x.watch(&x.bot, 2, &head, Some(&l)).await;
    x.end(&l).await;
    sqlx::query("delete from pr_watch_work")
        .execute(&x.pool)
        .await
        .unwrap();
    x.merged(&x.bot, &old).await;
    assert_eq!(x.works_of(&x.bot, "pr_watch").await, ["-"]);

    let (_, bs, l) = x.started(&x.b, Some(&head)).await;
    assert_eq!(x.watch(&x.bot, 2, &head, Some(&l)).await, rearmed);
    x.end(&l).await;
    x.merged(&x.bot, &rearmed).await;
    assert_eq!(
        x.works_of(&x.bot, "pr_watch").await,
        sorted(&["-", "-", &bs])
    );

    // 끝난 임대나 남의 임대, 턴 없이 건 감시도 빈다.
    let w = x.watch(&x.bot, 3, &head, Some(&l)).await;
    x.watch(&x.bot, 3, &head, None).await;
    x.merged(&x.bot, &w).await;
    assert_eq!(
        x.works_of(&x.bot, "pr_watch").await,
        sorted(&["-", "-", "-", &bs])
    );
}

/// 취소된 일의 감시 — 소식은 끊기지 않고 취소된 그 일을 단 채 온다(막는 것은 판정의 몫). 위임자는 그 일로 돌아가지 않는다. 새 위임으로 대체된
/// 일의 감시면 이어받은 일이 살아 있을 때 돌아간다.
#[tokio::test]
async fn a_canceled_works_watch_still_names_that_work() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for (n, (how, back)) in [
        ("open", true),
        ("canceled", false),
        ("replaced", true),
        ("heir stopped", false),
    ]
    .into_iter()
    .enumerate()
    {
        let (head, root, up, m, child) = x.handed().await;
        let l = x.lease_of(&second, &m).await;
        let w = x.watch(&second, 10 + n as i64, &head, Some(&l)).await;
        x.end(&l).await;
        if how == "canceled" {
            x.outcome(&x.delegation_of(&m).await, "canceled", None)
                .await;
        } else if how != "open" {
            let (_, heir) = x.again(&head, "report").await;
            if how == "heir stopped" {
                x.mark_stopped(&heir).await;
            }
        }
        x.end(&up).await;
        x.merged(&second, &w).await;
        assert!(x.works_of(&second, "pr_watch").await.contains(&child));
        let leads = x.works_of(&x.bot, "pr_watch_lead").await;
        assert_eq!(leads.contains(&root), back, "{how}: {leads:?}");
    }
}

/// 한도 대기 — 사람마다 하나씩 걸리고 저마다 멈춘 턴의 일로 깬다. 같은 사람의 다른 일이
/// 또 멈추면 이미 걸린 것에 기대고, 그 예약의 일은 빈다.
#[tokio::test]
async fn a_quota_wait_is_kept_apart_by_who_asked() {
    use harkroom_server::core::quota_wait::{Scheduled, Wait, schedule_line};
    let Some(x) = world().await else { return };
    // 사람 글은 걸린 예약을 앞당겨 울린다 — 세 턴을 먼저 돌리고 나란히 멈춘 것으로 본다.
    let (head, a1, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let (by_b, b1, l) = x.started(&x.b, Some(&head)).await;
    x.end(&l).await;
    let (again, _, l) = x.started(&x.a, Some(&head)).await;
    x.end(&l).await;
    for (cause, posted) in [
        (Some(&head), true),
        (Some(&by_b), true),
        (Some(&again), false),
        (Some(&by_b), false),
        // 모르는 턴은 일이 비워진 예약에 기댄다.
        (None, false),
    ] {
        let got = schedule_line(
            &x.st,
            &x.ch,
            &head,
            &x.bot.id,
            Wait::Until(0),
            cause.map(String::as_str),
        )
        .await
        .unwrap();
        assert_eq!(matches!(got, Scheduled::Posted(_)), posted, "{cause:?}");
    }

    assert_ne!(a1, b1);
    assert_eq!(x.reserved(&x.bot).await, sorted(&["-", &b1]));
}

/// 담당이 아닌 턴이 건 감시·한도 대기·예약은 빈다. 깨움은 남고, 담당의 턴이 건 것은 그대로 잇는다.
#[tokio::test]
async fn only_the_assignee_leaves_work_for_later() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, l) = x.started(&x.a, None).await;
    let borrowed = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "none")
        .await;
    let given = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    let child = x.stamped(&given, &second, "team_delegated").await.unwrap();
    for (n, cause, want) in [(1, &borrowed, "-"), (2, &given, child.as_str())] {
        let l = x.lease_of(&second, cause).await;
        assert!(x.turn_of(&second, cause).await.is_some());
        let mut c = x.pool.acquire().await.unwrap();
        let handed = wake_origin::handed_work(&mut c, &second.id, Some(cause)).await;
        assert_eq!(handed.as_deref().unwrap_or("-"), want);
        let by = Reminder::TurnEnd(&l);
        let ended = wake_origin::recalled(&mut c, &second.id, &head, by, Some(&head), None).await;
        assert_eq!(ended, None);
        // 알리는 목적이 자기 일이고 갈래가 같아도, 담당이 아닌 턴은 빈다.
        let own_goal = x.delegation_of(&given).await;
        let ended =
            wake_origin::recalled(&mut c, &second.id, &head, by, None, Some(&own_goal)).await;
        assert_eq!(ended.as_deref().unwrap_or("-"), want);
        drop(c);
        let w = x.watch(&second, n, &head, Some(&l)).await;
        x.end(&l).await;
        x.merged(&second, &w).await;
        assert!(x.stalled(&second, &head, cause).await, "{want}");
    }
    assert_eq!(
        x.works_of(&second, "pr_watch").await,
        sorted(&["-", &child])
    );
    assert_eq!(x.reserved(&second).await, sorted(&["-", &child]));
}

/// 두 일이 기댄 한도 대기는 어느 쪽 일도 달지 않는다 — 어느 쪽이 먼저 걸어도 대기는 하나이고 일은 빈다.
#[tokio::test]
async fn a_quota_wait_shared_by_two_works_carries_neither() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for canceled_first in [true, false] {
        let (head, _, l) = x.started(&x.a, None).await;
        let mut calls = Vec::new();
        for _ in 0..2 {
            calls.push(
                x.call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
                    .await,
            );
        }
        x.end(&l).await;
        for m in &calls {
            let l = x.lease_of(&second, m).await;
            x.end(&l).await;
        }
        sqlx::query("update team_delegation_item set outcome = 'canceled', closed_reason = null, closed_at = now() where delegation_id = $1::uuid")
            .bind(x.delegation_of(&calls[0]).await)
            .execute(&x.pool)
            .await
            .unwrap();
        if !canceled_first {
            calls.reverse();
        }
        let first = x.stamped(&calls[0], &second, "team_delegated").await;
        assert!(x.stalled(&second, &head, &calls[0]).await);
        assert_eq!(x.reserved(&second).await, [first.unwrap()]);
        assert!(!x.stalled(&second, &head, &calls[1]).await);
        assert_eq!(x.reserved(&second).await, ["-"]);
        sqlx::query("update agent_wake set canceled_at = now()")
            .execute(&x.pool)
            .await
            .unwrap();
    }
}

/// 목적 다시 알림 — 끝난 턴의 일이 그 목적과 같은 갈래일 때만 잇는다. 남의 목적, 임대가 아닌 글자는 빈다.
#[tokio::test]
async fn a_reminder_follows_the_ended_turn_only_for_its_own_goal() {
    let Some(x) = world().await else { return };
    let (head, _, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let (m, a2, l) = x.started(&x.a, Some(&head)).await;
    x.end(&l).await;
    let (by_b, _, lb) = x.started(&x.b, Some(&head)).await;
    x.end(&lb).await;
    let mut c = x.pool.acquire().await.unwrap();
    for (lease, goal, want) in [
        (l.as_str(), Some(head.as_str()), true),
        (&l, Some(&m), true),
        (&l, Some(&by_b), false),
        (&lb, Some(&head), false),
        (&l, None, false),
        ("plan.dispose", Some(&head), false),
    ] {
        let by = Reminder::TurnEnd(lease);
        let got = wake_origin::recalled(&mut c, &x.bot.id, &head, by, goal, None).await;
        assert_eq!(got, want.then(|| a2.clone()), "{lease} {goal:?}");
    }
}

/// 목적 다시 알림이 고르는 일(`wake_origin::recalled`) 도우미.
impl World {
    async fn remind(&self, thread: &str, by: Reminder<'_>, goal: &str) -> Option<String> {
        let mut c = self.pool.acquire().await.unwrap();
        wake_origin::recalled(&mut c, &self.bot.id, thread, by, Some(goal), None).await
    }

    async fn sweep(&self, head: &str) -> Option<String> {
        self.remind(head, Reminder::Sweep, head).await
    }

    /// 그 위임의 담당 항목을 이 결말로 바꾼다(담당의 글 없이).
    async fn outcome(&self, delegation: &str, outcome: &str, reason: Option<&str>) {
        sqlx::query(
            "update team_delegation_item set outcome = $2, closed_reason = $3, closed_at = now(), closed_by_message_id = null \
              where delegation_id = $1::uuid",
        )
        .bind(delegation)
        .bind(outcome)
        .bind(reason)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn mark_stopped(&self, work: &str) {
        self.run(
            "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, \
                    canceled_via = 'turn_stop' where id = $1::uuid",
            &[work],
        )
        .await;
    }

    /// A 가 시킨 턴이 `aw-second` 에게 넘긴다 — (머리, 뿌리 일, 임대, 위임 글, 하위 일).
    async fn handed(&self) -> (String, String, String, String, String) {
        let second = self.agent_named("aw-second").await;
        let (head, root, l) = self.started(&self.a, None).await;
        let m = self
            .call(
                &self.bot,
                Some(&head),
                &self.ch,
                &head,
                "aw-second",
                "report",
            )
            .await;
        let child = self.stamped(&m, &second, "team_delegated").await.unwrap();
        (head, root, l, m, child)
    }

    /// 그 턴이 같은 담당에게 다시 넘긴다 — 앞 위임은 대체된다. (위임 글, 하위 일).
    async fn again(&self, head: &str, expect: &str) -> (String, String) {
        let second = self.agent_named("aw-second").await;
        let m = self
            .call(&self.bot, Some(head), &self.ch, head, "aw-second", expect)
            .await;
        let w = self.stamped(&m, &second, "team_delegated").await.unwrap();
        (m, w)
    }

    async fn closed_as(&self, msg: &str) -> Option<String> {
        sqlx::query_scalar(
            "select i.closed_reason from team_delegation_item i join team_delegation d on d.id = i.delegation_id \
              where d.message_id = $1::uuid",
        )
        .bind(msg)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

/// 계획판을 훑어 부르는 알림은 그 스레드에서 목적 글쓴이가 시킨 최근 일을 잇는다. 다른 스레드의 일은 고르지 않는다.
#[tokio::test]
async fn a_sweep_follows_the_latest_work_of_the_goals_author() {
    let Some(x) = world().await else { return };
    let (head, root, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    assert_eq!(x.sweep(&head).await, Some(root));
    let (_, latest, l) = x.started(&x.a, Some(&head)).await;
    x.end(&l).await;
    let (other, elsewhere, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    assert_eq!(x.sweep(&head).await, Some(latest.clone()));
    assert_eq!(x.sweep(&other).await, Some(elsewhere));
    // 일을 세우지 않은 목적 글 — 글쓴이가 같을 때만.
    let quiet = x.say(&x.a, Some(&head), "a note").await;
    let theirs = x.say(&x.b, Some(&head), "a note").await;
    assert_eq!(x.remind(&head, Reminder::Sweep, &quiet).await, Some(latest));
    assert_eq!(x.remind(&head, Reminder::Sweep, &theirs).await, None);
    // 목적의 일이 다른 스레드에서 시킨 것이면 묶음이 다르다.
    assert_eq!(x.remind(&head, Reminder::Sweep, &other).await, None);
    // 담당의 소유자를 모르면 비운다.
    x.run(
        "update auth_work set assignee_owner_id = null where source_message_id = $1::uuid",
        &[&head],
    )
    .await;
    assert_eq!(x.sweep(&head).await, None);
}

/// 다시 알림이 건 예약에 그 일이 적힌다 — 훑기와 보고처 모두 실제 길로 본다.
#[tokio::test]
async fn a_scheduled_reminder_carries_the_chosen_work() {
    use harkroom_server::core::objective_loop::{claim, schedule};
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l, m, _) = x.handed().await;
    x.end(&l).await;
    let l = x.lease_of(&second, &m).await;
    x.report(&second, &m, &x.ch, &head).await;
    x.end(&l).await;
    let goal: String = sqlx::query_scalar(
        "with n as (select gen_random_uuid() as id) \
         insert into work (id, root_id, channel_id, thread_root_id, source_message_id, assignee_account_id, title) \
         select n.id, n.id, $1::uuid, $2::uuid, $2::uuid, $3::uuid, 'goal' from n returning id::text",
    )
    .bind(&x.ch)
    .bind(&head)
    .bind(&x.bot.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let d = x.delegation_of(&m).await;
    for by in [Reminder::Sweep, Reminder::ReportTo(&d)] {
        let (s, r) = claim(&x.pool, &goal, &x.bot.id, "plan.dispose", None, true, false)
            .await
            .unwrap()
            .unwrap();
        assert!(
            schedule(&x.st, &head, &x.bot.id, &goal, by, &s, r.unwrap(), &[])
                .await
                .unwrap()
        );
        assert_eq!(
            x.reserved(&x.bot).await,
            std::slice::from_ref(&root),
            "{by:?}"
        );
        x.run(
            "update agent_wake set canceled_at = now() where account_id = $1::uuid",
            &[&x.bot.id],
        )
        .await;
    }
}

/// 멈춘 목적의 알림은 그 뒤에 같은 사람이 새로 시킨 일로 이어지지 않는다.
#[tokio::test]
async fn a_stopped_goal_is_not_carried_into_newer_work() {
    let Some(x) = world().await else { return };
    let (head, root, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let (_, newer, l) = x.started(&x.a, Some(&head)).await;
    x.end(&l).await;
    let by = Reminder::TurnEnd(&l);
    assert_eq!(x.remind(&head, by, &head).await, Some(newer.clone()));
    assert_eq!(x.sweep(&head).await, Some(newer.clone()));
    // 새 일이 선 때보다 앞서 멈춘 것으로 적는다 — 「그 뒤에 멈춘 일」이 아니라 목적의 멈춤을 본다.
    x.mark_stopped(&root).await;
    x.run(
        "update auth_work set canceled_at = created_at where id = $1::uuid",
        &[&root],
    )
    .await;
    assert_eq!(x.remind(&head, by, &head).await, None);
    assert_eq!(x.sweep(&head).await, None);
    // 목적의 일이 아닌 앞 일의 멈춤이면 이어진다.
    let quiet = x.say(&x.a, Some(&head), "a note").await;
    assert_eq!(x.remind(&head, by, &quiet).await, Some(newer.clone()));
    // 이을 일 자체가 멈췄으면 빈다.
    x.mark_stopped(&newer).await;
    assert_eq!(x.remind(&head, Reminder::Sweep, &quiet).await, None);
}

/// 이을 일이 선 뒤에, 그 스레드에서 뻗어 나간 일이 멈췄으면 비운다. 앞서 멈춘 것과 관계없는 일의 멈춤은 상관없다.
#[tokio::test]
async fn a_later_stop_below_the_thread_blanks_the_sweep() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    // 담당의 턴만 멈춤 — 위쪽 일은 살아 있다.
    let (head, root, l, _, child) = x.handed().await;
    x.end(&l).await;
    assert_eq!(x.sweep(&head).await, Some(root.clone()));
    x.mark_stopped(&child).await;
    assert_eq!(x.canceled(&root).await, Some(false));
    assert_eq!(x.sweep(&head).await, None);
    // 그 뒤에 새로 시키면 앞서 멈춘 것이다.
    let (_, newer, l) = x.started(&x.a, Some(&head)).await;
    x.end(&l).await;
    let (gone, _, l, _, unrelated) = x.handed().await;
    x.end(&l).await;
    x.mark_stopped(&unrelated).await;
    assert_eq!(x.sweep(&gone).await, None);
    assert_eq!(x.sweep(&head).await, Some(newer.clone()));

    // 다른 스레드로 넘긴 일이 멈춤.
    let far = x.say(&x.b, None, "elsewhere").await;
    let (m, mine, l) = x.started(&x.a, Some(&head)).await;
    let there = x
        .call(&x.bot, Some(&m), &x.ch, &far, "aw-second", "report")
        .await;
    x.end(&l).await;
    let below = x.stamped(&there, &second, "team_delegated").await.unwrap();
    assert_eq!(x.sweep(&head).await, Some(mine.clone()));
    let d = x.delegation_of(&there).await;
    for (outcome, reason) in [
        ("canceled", None),
        ("timeout", None),
        ("closed", Some("delegator_close")),
        ("closed", Some("idle")),
    ] {
        x.outcome(&d, outcome, reason).await;
        assert_eq!(x.sweep(&head).await, None, "{outcome} {reason:?}");
    }
    x.run(
        "update team_delegation_item set outcome = null, closed_reason = null, closed_at = null where delegation_id = $1::uuid",
        &[&d],
    )
    .await;
    assert_eq!(x.sweep(&head).await, Some(mine));
    // 담당 항목을 모르면 비운다.
    x.run(
        "delete from team_delegation_item where delegation_id = $1::uuid",
        &[&d],
    )
    .await;
    assert_eq!(x.canceled(&below).await, None);
    assert_eq!(x.sweep(&head).await, None);
}

/// 목적 다시 알림이 보는 멈춤의 도우미.
impl World {
    async fn person_stop_line(&self, who: &Account, detail: Value, ago: &str) {
        self.run(
            "insert into audit_log (action, target, detail, at) \
             values ('agent.turn.canceled', $1, $2::jsonb, now() - $3::interval)",
            &[&who.id, &detail.to_string(), ago],
        )
        .await;
    }

    /// bot 이 자기가 넘긴 일을 스스로 거뒀다(`turn.cancel`).
    async fn take_back(&self, work: &str) {
        self.run(
            "with k as (update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'delegator_stop' \
                         where id = $1::uuid returning delegation_id) \
             update team_delegation_item set outcome = 'canceled', closed_at = now() where delegation_id = (select k.delegation_id from k)",
            &[work, &self.bot.id],
        )
        .await;
    }
}

/// 담당이 스스로 거둔 하위 일은, 그 뒤에 같은 사람이 카드에 답했으면 멈춤으로 세지 않는다.
#[tokio::test]
async fn a_piece_taken_back_is_no_stop_once_the_person_answers() {
    let Some(x) = world().await else { return };
    let (head, root, l, _, child) = x.handed().await;
    let early = x.ask(&head, &head).await;
    x.answer(&early, &x.a.0.id).await;
    x.take_back(&child).await;
    assert_eq!(x.sweep(&head).await, None, "answered before");
    let card = x.ask(&head, &head).await;
    assert_eq!(x.sweep(&head).await, None, "not answered");
    x.answer(&card, &x.a.0.id).await;
    x.end(&l).await;
    assert_eq!(x.sweep(&head).await, Some(root.clone()));
    // 거둔 일 자체는 멈춘 채다.
    assert_eq!(x.canceled(&child).await, Some(true));

    // 하나씩 어긋나면 비운다 — 되돌리면 다시 잇는다.
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let ask = |path: &str, v: &str| {
        format!(
            "update message set meta = jsonb_set(meta, '{path}', '{v}') where id = $1::uuid and $2::uuid is not null"
        )
    };
    let of_card = |set: &str| {
        format!("update message set {set} where id = $1::uuid and $2::uuid is not null")
    };
    let of_work = |set: &str| {
        format!("update auth_work set {set} where id = $2::uuid and $1::uuid is not null")
    };
    let of_item = |set: &str| {
        format!(
            "update team_delegation_item set {set} where $1::uuid is not null \
                and delegation_id = (select k.delegation_id from auth_work k where k.id = $2::uuid)"
        )
    };
    let off = format!(
        "update account set last_off_at = now() where id = '{}' and $1::uuid is not null and $2::uuid is not null",
        second.id
    );
    let mut cases: Vec<(&str, String)> = vec![
        (
            "someone else answered",
            ask("{ask,answeredBy}", &format!("\"{}\"", x.b.0.id)),
        ),
        ("in bulk", ask("{ask,answeredVia}", "\"bundle_bulk\"")),
        ("a mirror", ask("{ask,mirrorOf}", "\"x\"")),
        ("card deleted", of_card("deleted_at = now()")),
        (
            "another agent's card",
            of_card(&format!("author_id = '{}'", third.id)),
        ),
        ("in another thread", of_card("thread_root_id = null")),
        ("stopped by a person", of_work("canceled_via = 'turn_stop'")),
        (
            "by another agent",
            of_work(&format!("canceled_by_account_id = '{}'", third.id)),
        ),
        (
            "stopped again after",
            of_work("canceled_at = now() + interval '1 minute'"),
        ),
        (
            "ended after",
            of_item("closed_at = now() + interval '1 minute'"),
        ),
        ("timed out", of_item("outcome = 'timeout'")),
        (
            "closed by the lead",
            of_item("outcome = 'closed', closed_reason = 'delegator_close'"),
        ),
        ("delegate was off", off),
        (
            "a permission request points at it",
            format!(
                "insert into permission_request (agent_id, kind, target, reason, channel_id, thread_root_id, expires_at, card_message_id) \
                 select '{}', 'tool', 'Bash(ls -l:*)', 'r', '{}', '{}', now(), $1::uuid where $2::uuid is not null",
                x.bot.id, x.ch, head
            ),
        ),
    ];
    for k in [
        "permissionRequest",
        "permissionMirror",
        "mergeDenial",
        "loopStall",
        "stuckCard",
    ] {
        cases.push((k, ask(&format!("{{{k}}}"), "{}")));
    }
    for (name, sql) in cases {
        let mut tx = x.pool.begin().await.unwrap();
        let sweep = async |c: &mut sqlx::PgConnection| {
            wake_origin::recalled(c, &x.bot.id, &head, Reminder::Sweep, Some(&head), None).await
        };
        assert_eq!(sweep(&mut tx).await, Some(root.clone()), "before {name}");
        let done = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(&card)
            .bind(&child)
            .execute(&mut *tx)
            .await
            .unwrap();
        assert_eq!(done.rows_affected(), 1, "{name}");
        assert_eq!(sweep(&mut tx).await, None, "{name}");
        tx.rollback().await.unwrap();
    }

    // 다른 스레드로 넘긴 일을 거둔 것도 같다. 그 담당의 턴을 거기서 사람이 멈춘 기록이 있으면 비운다.
    let far = x.say(&x.b, None, "elsewhere").await;
    let (m, mine, l) = x.started(&x.a, Some(&head)).await;
    let there = x
        .call(&x.bot, Some(&m), &x.ch, &far, "aw-second", "report")
        .await;
    let below = x.stamped(&there, &second, "team_delegated").await.unwrap();
    x.take_back(&below).await;
    let card = x.ask(&head, &m).await;
    x.answer(&card, &x.a.0.id).await;
    x.end(&l).await;
    assert_eq!(x.sweep(&head).await, Some(mine));
    x.person_stop_line(
        &second,
        json!({ "channelId": x.ch, "threadRootId": far, "mode": "mention" }),
        "0 seconds",
    )
    .await;
    assert_eq!(x.sweep(&head).await, None);
}

/// 이을 일이 선 뒤에 그 스레드에서 사람이 턴을 멈춘 기록이 있으면 비운다. 새로 시키면 다시 잇는다.
#[tokio::test]
async fn a_stop_recorded_only_in_the_audit_blanks_the_sweep() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (other, _, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let (head, root, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let line = |mode: Option<&str>, thread: &str, via: Option<&str>| {
        let mut d = json!({ "channelId": x.ch, "threadRootId": thread });
        for (k, v) in [("mode", mode), ("via", via)] {
            if let Some(v) = v {
                d[k] = json!(v);
            }
        }
        d
    };
    // 앞선 멈춤, 다른 스레드의 멈춤, 넘긴 에이전트의 멈춤, 사람이 연 터미널.
    x.person_stop_line(&x.bot, line(Some("mention"), &head, None), "1 hour")
        .await;
    x.person_stop_line(&x.bot, line(Some("mention"), &other, None), "0 seconds")
        .await;
    x.person_stop_line(&second, line(None, &head, Some("delegator")), "0 seconds")
        .await;
    x.person_stop_line(&x.bot, line(Some("interactive"), &head, None), "0 seconds")
        .await;
    assert_eq!(x.sweep(&head).await, Some(root));
    assert_eq!(x.sweep(&other).await, None);
    for (who, detail) in [
        (&x.bot, line(Some("mention"), &head, None)),
        (&x.bot, line(Some("mention"), &head, Some("requester"))),
        (&second, line(None, &head, Some("cancel_down"))),
        (&x.bot, line(Some(""), &head, None)),
        (&x.bot, line(None, &head, None)),
        (&x.bot, json!({ "channelId": x.ch })),
        (&x.bot, json!({})),
    ] {
        let (_, newer, l) = x.started(&x.a, Some(&head)).await;
        x.end(&l).await;
        assert_eq!(x.sweep(&head).await, Some(newer));
        x.person_stop_line(who, detail.clone(), "0 seconds").await;
        assert_eq!(x.sweep(&head).await, None, "{detail}");
    }
}

/// 다른 스레드로 넘긴 일의 담당을 거기서 사람이 멈춘 기록이 있으면, 이미 보고한 일이어도 비운다. 새로 시키면 다시 잇는다.
#[tokio::test]
async fn a_stop_recorded_where_the_work_went_blanks_the_sweep() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let far = x.say(&x.b, None, "elsewhere").await;
    let unrelated = x.say(&x.b, None, "unrelated").await;
    let line = |thread: &str, mode: &str| json!({ "channelId": x.ch, "threadRootId": thread, "mode": mode });
    let (head, _, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    for (who, detail) in [
        (&second, line(&far, "mention")),
        (&second, line(&far, "")),
        (
            &second,
            json!({ "channelId": x.ch, "threadRootId": far, "via": "cancel_down" }),
        ),
        (&second, json!({ "channelId": x.ch, "mode": "mention" })),
    ] {
        let (m, mine, l) = x.started(&x.a, Some(&head)).await;
        let there = x
            .call(&x.bot, Some(&m), &x.ch, &far, "aw-second", "report")
            .await;
        x.end(&l).await;
        let below = x.lease_of(&second, &there).await;
        x.report(&second, &there, &x.ch, &far).await;
        x.end(&below).await;
        // 일이 서기 전의 멈춤, 다른 스레드의 멈춤, 거기서 다른 에이전트의 멈춤, 넘긴 에이전트의 멈춤, 사람이 연 터미널.
        x.person_stop_line(&second, line(&far, "mention"), "1 hour")
            .await;
        x.person_stop_line(&second, line(&unrelated, "mention"), "0 seconds")
            .await;
        x.person_stop_line(&third, line(&far, "mention"), "0 seconds")
            .await;
        x.person_stop_line(
            &second,
            json!({ "channelId": x.ch, "threadRootId": far, "via": "delegator" }),
            "0 seconds",
        )
        .await;
        x.person_stop_line(&second, line(&far, "interactive"), "0 seconds")
            .await;
        assert_eq!(x.sweep(&head).await, Some(mine), "before {detail}");
        x.person_stop_line(who, detail.clone(), "0 seconds").await;
        assert_eq!(x.sweep(&head).await, None, "{detail}");
    }
}

/// 담당 에이전트가 그 뒤에 꺼졌으면 비운다. 다시 켜도 그 앞의 일은 그대로다.
#[tokio::test]
async fn an_agent_turned_off_later_blanks_the_sweep() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l, _, _) = x.handed().await;
    x.end(&l).await;
    assert_eq!(x.sweep(&head).await, Some(root));
    for sql in [
        "update account set disabled_at = now() where id = $1::uuid",
        "update account set disabled_at = null where id = $1::uuid",
    ] {
        x.run(sql, &[&second.id]).await;
        assert_eq!(x.sweep(&head).await, None);
    }
    let (_, newer, l) = x.started(&x.a, Some(&head)).await;
    x.end(&l).await;
    assert_eq!(x.sweep(&head).await, Some(newer));
}

/// 그 스레드에서 이 에이전트를 깨운 다른 사람이 있으면 비운다 — 새 글, 일을 남기지 않는 글, 취소된 깨움, 카드 답, 다른 사람이 시킨 일로 깬 것.
#[tokio::test]
async fn another_person_in_the_thread_blanks_the_sweep() {
    let Some(x) = world().await else { return };
    let (head, root, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let theirs = x.say(&x.b, Some(&head), "a note").await;
    let mine = x.say(&x.a, Some(&head), "a note").await;
    assert_eq!(x.sweep(&head).await, Some(root.clone()));
    let wake = "insert into wake (account_id, message_id, channel_id, thread_root_id, reason, origin, state, auth_work_id) \
        select $1::uuid, m.id, m.channel_id, m.thread_root_id, 'mention', $3, $4, nullif($5, '')::uuid \
          from message m where m.id = $2::uuid";
    let clear = "delete from wake where message_id = $1::uuid";
    for (msg, origin, state, want) in [
        (&theirs, "message_edit", "done", false),
        (&theirs, "scheduled_post", "done", false),
        (&theirs, "human_reply", "done", false),
        (&theirs, "human_reply", "canceled", false),
        (&mine, "message_edit", "done", true),
        (&mine, "scheduled_post", "done", true),
    ] {
        x.run(wake, &[&x.bot.id, msg, origin, state, ""]).await;
        assert_eq!(
            x.sweep(&head).await,
            want.then(|| root.clone()),
            "{origin} {state}"
        );
        x.run(clear, &[msg]).await;
    }
    // 에이전트의 글로 깼어도 거기 적힌 일을 다른 사람이 시켰으면 비운다.
    let (_, by_b, l) = x.started(&x.b, None).await;
    x.end(&l).await;
    let second = x.agent_named("aw-second").await;
    let post: String = sqlx::query_scalar(
        "insert into message (channel_id, author_id, kind, body, thread_root_id) \
         values ($1::uuid, $2::uuid, 'user', 'hi', $3::uuid) returning id::text",
    )
    .bind(&x.ch)
    .bind(&second.id)
    .bind(&head)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    for (work, want) in [("", true), (root.as_str(), true), (by_b.as_str(), false)] {
        x.run(wake, &[&x.bot.id, &post, "agent_call", "done", work])
            .await;
        assert_eq!(x.sweep(&head).await, want.then(|| root.clone()), "{work}");
        x.run(clear, &[&post]).await;
    }
    // 다른 사람의 새 부름.
    let m = x.say(&x.b, Some(&head), "@aw-bot mine too").await;
    assert_eq!(x.sweep(&head).await, None);
    x.run(clear, &[&m]).await;
    x.run(
        "delete from auth_work where source_message_id = $1::uuid",
        &[&m],
    )
    .await;
    // 카드 답.
    for (actor, want) in [(&x.a.0.id, true), (&x.b.0.id, false)] {
        assert_eq!(x.sweep(&head).await, Some(root.clone()));
        let (m, newer, l) = x.started(&x.a, Some(&head)).await;
        let card = x.ask(&head, &m).await;
        x.end(&l).await;
        x.answer(&card, actor).await;
        assert_eq!(x.sweep(&head).await, want.then_some(newer));
        x.run(clear, &[&card]).await;
        x.run(clear, &[&m]).await;
        x.run(
            "delete from auth_work where source_message_id = $1::uuid",
            &[&m],
        )
        .await;
    }
}

/// 턴이 끝나 부르는 알림은, 끝난 턴의 일이 비었으면 스레드의 최근 일로 채우지 않는다.
#[tokio::test]
async fn an_ended_turn_without_work_is_not_filled_in() {
    let Some(x) = world().await else { return };
    let (head, root, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let quiet = x.say(&x.a, Some(&head), "a note").await;
    for goal in [&head, &quiet] {
        let by = Reminder::TurnEnd(&l);
        assert_eq!(x.remind(&head, by, goal).await, Some(root.clone()));
    }
    x.run(
        "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
        &[&l],
    )
    .await;
    assert_eq!(x.sweep(&head).await, Some(root));
    for goal in [&head, &quiet] {
        assert_eq!(x.remind(&head, Reminder::TurnEnd(&l), goal).await, None);
    }
}

/// 목적의 일이 기록돼 있지 않으면 끝난 턴의 일이 그 스레드의 최근 일과 같은 묶음일 때만 잇는다. 넘겨받은 목적이면 늘 빈다.
#[tokio::test]
async fn a_goal_without_a_record_needs_the_same_thread_and_people() {
    let Some(x) = world().await else { return };
    let (head, _, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let (_, latest, l) = x.started(&x.a, Some(&head)).await;
    x.end(&l).await;
    let (_, _, far) = x.started(&x.a, None).await;
    x.end(&far).await;
    let quiet = x.say(&x.a, Some(&head), "a note").await;
    let by = Reminder::TurnEnd(&l);
    assert_eq!(x.remind(&head, by, &quiet).await, Some(latest));
    let by_far = Reminder::TurnEnd(&far);
    assert_eq!(x.remind(&head, by_far, &quiet).await, None);
    let unknown = "00000000-0000-4000-8000-000000000001";
    let mut c = x.pool.acquire().await.unwrap();
    for by in [by, Reminder::Sweep] {
        let got =
            wake_origin::recalled(&mut c, &x.bot.id, &head, by, Some(&quiet), Some(unknown)).await;
        assert_eq!(got, None, "{by:?}");
    }
}

/// 보고처 알림은 닫힌 부름을 건 자기 일을 잇는다 — 최근 일이 아니다. 담당의 글 없이 끝났거나 목적 글쓴이가 시킨 일이 아니면 빈다.
#[tokio::test]
async fn a_report_to_reminder_returns_to_the_work_of_that_call() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l, m, _) = x.handed().await;
    x.end(&l).await;
    let (_, latest, l) = x.started(&x.a, Some(&head)).await;
    x.end(&l).await;
    let d = x.delegation_of(&m).await;
    let by = Reminder::ReportTo(&d);
    assert_eq!(x.remind(&head, by, &head).await, None, "아직 열려 있다");
    let l = x.lease_of(&second, &m).await;
    x.report(&second, &m, &x.ch, &head).await;
    x.end(&l).await;
    assert_ne!(root, latest);
    assert_eq!(x.remind(&head, by, &head).await, Some(root.clone()));
    let theirs = x.say(&x.b, Some(&head), "a note").await;
    assert_eq!(x.remind(&head, by, &theirs).await, None);
    for (outcome, reason) in [
        ("closed", Some("delegator_close")),
        ("canceled", None),
        ("timeout", None),
    ] {
        x.outcome(&d, outcome, reason).await;
        assert_eq!(x.remind(&head, by, &head).await, None, "{outcome}");
    }
}

/// 새 위임으로 대체된 일은 이어받은 일이 살아 있으면 멈춘 것이 아니다 — `reply` 로 맡긴 것도, 두 번 대체된 것도 같다.
#[tokio::test]
async fn a_replaced_piece_is_not_a_stop_while_its_heir_lives() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for expect in ["report", "reply"] {
        let (head, root, l, m, old) = x.handed().await;
        let (next, _) = x.again(&head, expect).await;
        assert_eq!(x.closed_as(&m).await.as_deref(), Some("superseded"));
        assert_eq!(x.canceled(&old).await, Some(false));
        assert_eq!(x.sweep(&head).await, Some(root.clone()), "{expect}: 열림");
        let (last, _) = x.again(&head, expect).await;
        assert_eq!(x.closed_as(&next).await.as_deref(), Some("superseded"));
        assert_eq!(x.sweep(&head).await, Some(root.clone()), "{expect}: 두 번");
        x.end(&l).await;
        let l = x.lease_of(&second, &last).await;
        x.report(&second, &last, &x.ch, &head).await;
        x.end(&l).await;
        assert_eq!(x.sweep(&head).await, Some(root), "{expect}: 보고됨");
    }
}

/// 이어받은 일이 멈췄거나, 기록이 없거나, 다른 사람·다른 소유자의 일이면 대체된 일은 멈춘 것이다. 대체되기 전에 턴이 멈춘 일도 같다.
#[tokio::test]
async fn a_replaced_piece_without_a_living_heir_is_a_stop() {
    let Some(x) = world().await else { return };
    let (by_b, _, l) = x.started(&x.b, None).await;
    x.end(&l).await;
    let cases: [(&str, &'static str, bool); 6] = [
        (
            "heir stopped",
            "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, \
                    canceled_via = 'turn_stop' where id = $1::uuid and $2::uuid is not null and $3::uuid is not null",
            false,
        ),
        (
            "heir without a record",
            "delete from auth_work where id = $1::uuid and $2::uuid is not null and $3::uuid is not null",
            false,
        ),
        (
            "heir asked by someone else",
            "update auth_work set requester_account_id = $3::uuid where id = $1::uuid and $2::uuid is not null",
            false,
        ),
        (
            "heir of an unknown owner",
            "update auth_work set assignee_owner_id = null where id = $1::uuid and $2::uuid is not null and $3::uuid is not null",
            false,
        ),
        (
            "old turn stopped",
            "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, \
                    canceled_via = 'turn_stop' where id = $2::uuid and $1::uuid is not null and $3::uuid is not null",
            false,
        ),
        (
            "nothing",
            "select 1 where $1::uuid is not null and $2::uuid is not null and $3::uuid is not null",
            true,
        ),
    ];
    for (name, sql, want) in cases {
        let (head, root, l, _, old) = x.handed().await;
        let (_, heir) = x.again(&head, "report").await;
        x.end(&l).await;
        x.run(sql, &[&heir, &old, &x.b.0.id]).await;
        assert_eq!(x.sweep(&head).await, want.then_some(root), "{name}");
    }

    // 이어받은 일이 다른 스레드에서 시킨 일 아래에 있으면 그 위쪽까지 본다.
    let (head, root, l, _, _) = x.handed().await;
    x.end(&l).await;
    let (m, above, l) = x.started(&x.a, None).await;
    x.call(&x.bot, Some(&m), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    assert_eq!(x.sweep(&head).await, Some(root));
    x.mark_stopped(&above).await;
    assert_eq!(x.sweep(&head).await, None);
    assert_ne!(by_b, m);
}

/// 담당의 턴이 이을 일보다 먼저 멈추고 대체는 그 뒤에 됐어도 비운다. 멈춘 적이 없으면 대체가 언제였든 잇는다.
#[tokio::test]
async fn a_piece_stopped_before_and_replaced_after_blanks_the_sweep() {
    let Some(x) = world().await else { return };
    for stopped in [false, true] {
        let (head, _, l, m, old) = x.handed().await;
        x.end(&l).await;
        if stopped {
            x.mark_stopped(&old).await;
        }
        let (newer, root, l) = x.started(&x.a, Some(&head)).await;
        assert_eq!(x.sweep(&head).await, Some(root.clone()), "before");
        x.call(&x.bot, Some(&newer), &x.ch, &head, "aw-second", "report")
            .await;
        x.end(&l).await;
        assert_eq!(x.closed_as(&m).await.as_deref(), Some("superseded"));
        assert_eq!(
            x.sweep(&head).await,
            (!stopped).then_some(root),
            "{stopped}"
        );
    }
}

/// 대체된 담당이 그 전에 다시 맡긴 일은 열려 있으면 멈춘 것이 아니다. 그 일이 스스로 멈췄으면 멈춘 것이다.
#[tokio::test]
async fn what_a_replaced_piece_handed_on_is_judged_by_itself() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let (head, root, l, m, _) = x.handed().await;
    let inner = x.lease_of(&second, &m).await;
    let on = x
        .call(&second, Some(&m), &x.ch, &head, "aw-third", "report")
        .await;
    x.end(&inner).await;
    let leaf = x.stamped(&on, &third, "team_delegated").await.unwrap();
    x.again(&head, "report").await;
    x.end(&l).await;
    assert_eq!(x.canceled(&leaf).await, Some(false));
    assert_eq!(x.sweep(&head).await, Some(root));
    x.mark_stopped(&leaf).await;
    assert_eq!(x.sweep(&head).await, None);
}

/// 목적을 닫을 때의 취소는 다시 알림의 조건을 타지 않는다 — 이미 멈춘 목적이어도, 목적의 일이 기록돼 있지 않아도, 그 스레드에 다른 사람의 글이
/// 있어도 카드를 부른 턴의 일에 적는다. 다른 사람이 시켰거나 다른 스레드에서 시킨 턴의 일에는 적지 않는다.
#[tokio::test]
async fn closing_a_goal_marks_its_turn_without_the_reminder_conditions() {
    let Some(x) = world().await else { return };
    for recorded in [true, false] {
        let (head, root, l) = x.started(&x.a, None).await;
        x.end(&l).await;
        let (_, by_b, theirs) = x.started(&x.b, Some(&head)).await;
        x.end(&theirs).await;
        let (_, elsewhere, far) = x.started(&x.a, None).await;
        x.end(&far).await;
        let (_, last, mine) = x.started(&x.a, Some(&head)).await;
        x.end(&mine).await;
        let goal = if recorded {
            x.mark_stopped(&root).await;
            head.clone()
        } else {
            x.say(&x.a, Some(&head), "a note").await
        };
        let mut c = x.pool.acquire().await.unwrap();
        for lease in [&theirs, &far, &mine] {
            if recorded && lease == &far {
                continue;
            }
            wake_origin::cancel_goal(&mut c, &x.bot.id, &goal, Some(lease), &x.a.0.id).await;
        }
        assert_eq!(x.canceled_via(&by_b).await, None);
        assert_eq!(x.canceled_via(&elsewhere).await, None);
        assert_eq!(x.canceled_via(&last).await.as_deref(), Some("goal_close"));
    }
}

/// 시킨 사람이 같아도 다른 소유자의 에이전트가 낀 사슬은 다른 갈래다.
#[tokio::test]
async fn a_chain_through_another_owner_is_another_lane() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.b.0).await;
    let (head, _, l) = x.started(&x.a, None).await;
    let direct = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    let via = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-third", "report")
        .await;
    x.end(&l).await;
    let l = x.lease_of(&third, &via).await;
    let far = x
        .call(&third, Some(&via), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    let mut lanes = Vec::new();
    let mut c = x.pool.acquire().await.unwrap();
    for m in [&direct, &far] {
        let w = x.stamped(m, &second, "team_delegated").await.unwrap();
        lanes.push(wake_origin::lane(&mut c, &w).await.unwrap());
    }
    assert_ne!(lanes[0], lanes[1]);
    assert!(lanes.iter().all(|l| l.starts_with(&x.a.0.id)));
}

/// 계획 자동 진행은 켠 글의 일을 잇는다. 켠 사람이 아니거나 꺼지면 빈다.
#[tokio::test]
async fn auto_progress_follows_the_post_that_turned_it_on() {
    use harkroom_server::loops::thread_plan_auto::{plan_auto_range_of, wake};
    let Some(x) = world().await else { return };
    let (head, root, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let doc = json!({ "managerId": x.bot.id, "steps": [
        { "id": "s1", "title": "one", "state": "pending", "dependsOn": [] } ] });
    let range = Value::Object(plan_auto_range_of(&doc, "s1"));
    sqlx::query(
        "insert into thread_plan(root_id, channel_id, doc, auto_until, auto_source, auto_by, auto_at, auto_range) \
         values ($1::uuid, $2::uuid, $3::jsonb, 's1', $1::uuid, $4::uuid, now(), $5::jsonb)",
    )
    .bind(&head)
    .bind(&x.ch)
    .bind(doc.to_string())
    .bind(&x.a.0.id)
    .bind(range.to_string())
    .execute(&x.pool)
    .await
    .unwrap();
    wake(&x.st, &head).await.unwrap();
    assert_eq!(x.works_of(&x.bot, "plan_auto").await, [root]);

    let mut c = x.pool.acquire().await.unwrap();
    let s = wake_origin::plan_auto(&mut c, Some(&head), &x.b.0.id).await;
    assert_eq!(s.work(), None);
    sqlx::query("update thread_plan set auto_until = null")
        .execute(&x.pool)
        .await
        .unwrap();
    let s = wake_origin::plan_auto(&mut c, Some(&head), &x.a.0.id).await;
    assert_eq!(s.work(), None);
}

/// 스위치 시험은 연 턴의 일을 적어 둔다 — 결과 알림은 그 턴이 끝난 뒤에 선다.
#[tokio::test]
async fn a_switch_trial_keeps_the_work_of_the_turn_that_opened_it() {
    use harkroom_server::core::switch_trial::{SPECS, open};
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l) = x.started(&x.a, None).await;
    let spec = &SPECS[0];
    let sw = harkroom_server::core::switches::find(spec.key).unwrap();
    open(
        &x.pool,
        sw,
        spec.target,
        spec,
        &second.id,
        &x.bot.id,
        &x.ch,
        &head,
        Some(&head),
    )
    .await
    .unwrap()
    .unwrap();
    x.end(&l).await;
    let got: Option<String> = sqlx::query_scalar("select auth_work_id::text from switch_trial")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert_eq!(got, Some(root));
}

impl World {
    async fn canceled(&self, work: &str) -> Option<bool> {
        let mut c = self.pool.acquire().await.unwrap();
        wake_origin::canceled(&mut c, work).await
    }

    /// 사람 A 가 `who` 의 턴(원인 글 `cause`)을 멈췄다.
    async fn stop(&self, who: &Account, root: &str, cause: &str) -> Option<Unmarked> {
        wake_origin::cancel_turn(
            &self.pool,
            &who.id,
            &self.ch,
            root,
            cause,
            &self.a.0.id,
            StopVia::Person,
        )
        .await
    }

    async fn canceled_via(&self, work: &str) -> Option<String> {
        sqlx::query_scalar("select canceled_via from auth_work where id = $1::uuid")
            .bind(work)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// 멈춘 뿌리 턴의 감시는 그대로 깨우되 그 일은 취소로 읽힌다 — 아래로 넘긴 일도 같다. 멈춘 뒤 새로 시킨 일은 아니다.
#[tokio::test]
async fn a_watch_of_a_stopped_root_turn_reads_as_canceled() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for ended_first in [false, true] {
        let (head, root, l) = x.started(&x.a, None).await;
        let w = x
            .watch(&x.bot, 30 + i64::from(ended_first), &head, Some(&l))
            .await;
        let m = x
            .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
            .await;
        let child = x.stamped(&m, &second, "team_delegated").await.unwrap();
        assert_eq!(x.canceled(&root).await, Some(false));
        assert_eq!(x.canceled(&child).await, Some(false));
        if ended_first {
            x.end(&l).await;
        }
        assert_eq!(x.stop(&x.bot, &head, &head).await, None);
        assert_eq!(
            x.stop(&x.bot, &head, &head).await,
            None,
            "이미 적힌 일은 못 적은 것이 아니다"
        );
        x.end(&l).await;
        x.merged(&x.bot, &w).await;
        assert!(x.works_of(&x.bot, "pr_watch").await.contains(&root));
        assert_eq!(x.canceled(&root).await, Some(true));
        assert_eq!(x.canceled(&child).await, Some(true));
        assert_eq!(x.canceled_via(&root).await.as_deref(), Some("turn_stop"));
        let (_, again, l) = x.started(&x.a, Some(&head)).await;
        x.end(&l).await;
        assert_eq!(x.canceled(&again).await, Some(false));
    }
}

/// 일을 모르거나 담당이 아닌 턴의 멈춤은 아무 일도 취소하지 않는다. 오래전에 끝난 턴도 같다. 까닭은 저마다 다른 코드로 돌아온다.
#[tokio::test]
async fn an_unknown_turn_cancels_nothing() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l) = x.started(&x.a, None).await;
    let borrowed = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "none")
        .await;
    x.lease_of(&second, &borrowed).await;
    assert_eq!(
        x.turn_of(&second, &borrowed).await.as_ref(),
        Some(&root),
        "남의 일을 단 턴이어야 한다"
    );
    for (who, thread, cause, why) in [
        (&second, &head, borrowed.as_str(), Unmarked::NotOwner),
        (&x.bot, &head, "", Unmarked::NoCause),
        (&x.bot, &head, &borrowed, Unmarked::NoLease),
        (&x.bot, &borrowed, &head, Unmarked::NoLease),
        (&x.bot, &String::new(), &head, Unmarked::NoPlace),
    ] {
        assert_eq!(x.stop(who, thread, cause).await, Some(why));
    }
    // 같은 원인 글의 임대가 둘(막 끝난 것과 도는 것)인데 하나에만 일이 있으면 어느 턴인지 모른다. 둘 다 없으면 일을 모른다.
    let twin: String = sqlx::query_scalar(
        "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, ended_at) \
         select gen_random_uuid()::text, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, now() \
           from secret_turn_lease where id = $1::uuid returning id::text",
    )
    .bind(&l)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    for (lease, why) in [(&twin, Unmarked::Split), (&l, Unmarked::NoWork)] {
        sqlx::query("update secret_turn_lease set auth_work_id = null where id = $1::uuid")
            .bind(lease)
            .execute(&x.pool)
            .await
            .unwrap();
        assert_eq!(x.stop(&x.bot, &head, &head).await, Some(why));
    }
    sqlx::query("update secret_turn_lease set auth_work_id = $1::uuid where cause_message_id = $2::uuid and agent_id = $3::uuid")
        .bind(&root)
        .bind(&head)
        .bind(&x.bot.id)
        .execute(&x.pool)
        .await
        .unwrap();
    sqlx::query(
        "update secret_turn_lease set ended_at = now() - interval '2 minutes' where id in ($1::uuid, $2::uuid)",
    )
    .bind(&l)
    .bind(&twin)
    .execute(&x.pool)
    .await
    .unwrap();
    assert_eq!(x.stop(&x.bot, &head, &head).await, Some(Unmarked::NoLease));
    let touched: i64 =
        sqlx::query_scalar("select count(*) from auth_work where canceled_at is not null and thread_root_id = $1::uuid")
            .bind(&head)
            .fetch_one(&x.pool)
            .await
            .unwrap();
    assert_eq!(touched, 0);
}

/// 위임의 취소도 같은 읽기에서 보인다 — 담당의 일만이고 위임자의 일은 아니다. 읽을 줄이 없으면 모름이다.
#[tokio::test]
async fn a_canceled_delegation_reads_as_canceled() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l) = x.started(&x.a, None).await;
    let m = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    let child = x.stamped(&m, &second, "team_delegated").await.unwrap();
    settle_canceled_turn(&x.pool, &head, &second.id, "").await;
    assert_eq!(x.canceled(&child).await, Some(true));
    assert_eq!(x.canceled(&root).await, Some(false));
    sqlx::query("delete from team_delegation_item where delegation_id = $1::uuid")
        .bind(x.delegation_of(&m).await)
        .execute(&x.pool)
        .await
        .unwrap();
    assert_eq!(x.canceled(&child).await, None);
    assert_eq!(x.canceled(&head).await, None);
    // 모름과 취소가 한 사슬에 있으면 취소다.
    sqlx::query(
        "update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid",
    )
    .bind(&root)
    .bind(&x.a.0.id)
    .execute(&x.pool)
    .await
    .unwrap();
    assert_eq!(x.canceled(&child).await, Some(true));
}

/// 에이전트를 끄면 그때까지의 일과 그 아래로 넘긴 일이 취소로 읽힌다. 다시 켜도 그대로이고, 켠 뒤 새로 시킨 일만 살아 있다.
/// 담당만 꺼도 위임자의 일은 그대로다. 쉬게 하기와 사람 계정은 상관없다.
#[tokio::test]
async fn work_from_before_the_agent_was_off_reads_as_canceled() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let set = async |sql: &'static str, id: &str| {
        sqlx::query(sql).bind(id).execute(&x.pool).await.unwrap();
    };
    const OFF: &str = "update account set disabled_at = now() where id = $1::uuid";
    const ON: &str = "update account set disabled_at = null where id = $1::uuid";
    let (head, root, l) = x.started(&x.a, None).await;
    let m = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    let child = x.stamped(&m, &second, "team_delegated").await.unwrap();
    set(
        "update agent_config set stop_requested_at = now() where account_id = $1::uuid",
        &x.bot.id,
    )
    .await;
    set(OFF, &x.a.0.id).await;
    set(ON, &x.a.0.id).await;
    assert_eq!(x.canceled(&root).await, Some(false));
    assert_eq!(x.canceled(&child).await, Some(false));

    set(OFF, &second.id).await;
    assert_eq!(x.canceled(&child).await, Some(true));
    assert_eq!(x.canceled(&root).await, Some(false));

    let (_, other, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    set(OFF, &x.bot.id).await;
    assert_eq!(x.canceled(&other).await, Some(true));
    // 꺼져 있던 사이에 생긴 일 — 켠 뒤에도 취소다.
    let between: String = sqlx::query_scalar(
        "with n as (select gen_random_uuid() as id) \
         insert into auth_work(id, root_id, requester_account_id, source_message_id, channel_id, thread_root_id, assignee_account_id) \
         select n.id, n.id, k.requester_account_id, gen_random_uuid(), k.channel_id, k.thread_root_id, k.assignee_account_id \
           from auth_work k, n where k.id = $1::uuid returning id::text",
    )
    .bind(&other)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    set(ON, &x.bot.id).await;
    set(ON, &second.id).await;
    for w in [&root, &child, &other, &between] {
        assert_eq!(x.canceled(w).await, Some(true));
    }
    // 같은 값을 다시 쓴 것은 끈 것이 아니다.
    let (head, fresh, l) = x.started(&x.a, None).await;
    set(ON, &x.bot.id).await;
    assert_eq!(x.canceled(&fresh).await, Some(false));
    // 조상의 담당만 껐다 켜도 아래 일이 취소로 읽힌다.
    let m = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    let below = x.stamped(&m, &second, "team_delegated").await.unwrap();
    assert_eq!(x.canceled(&below).await, Some(false));
    set(OFF, &x.bot.id).await;
    set(ON, &x.bot.id).await;
    assert_eq!(x.canceled(&below).await, Some(true));
    let (_, last, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    assert_eq!(x.canceled(&last).await, Some(false));
}

/// 끝난 위임의 하위 일은 담당의 글로 끝났을 때만 살아 있다. 위임자의 일은 어느 결말에도 그대로다.
#[tokio::test]
async fn a_finished_delegation_is_alive_only_by_the_delegates_own_post() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l) = x.started(&x.a, None).await;
    let m = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    let child = x.stamped(&m, &second, "team_delegated").await.unwrap();
    let d = x.delegation_of(&m).await;
    let post = x.report(&second, &m, &x.ch, &head).await;
    for (outcome, reason, with_post, without) in [
        (None, None, false, false),
        (Some("reported"), None, false, true),
        (Some("done"), None, false, true),
        (Some("failed"), None, false, true),
        (Some("closed"), Some("delegator_close"), false, true),
        (Some("closed"), Some("superseded"), false, true),
        (Some("closed"), Some("idle"), false, true),
        (Some("timeout"), None, true, true),
        (Some("canceled"), None, true, true),
    ] {
        for (by, want) in [(Some(&post), with_post), (None, without)] {
            sqlx::query(
                "update team_delegation_item set outcome = $2, closed_reason = $3, closed_by_message_id = $4::uuid \
                  where delegation_id = $1::uuid",
            )
            .bind(&d)
            .bind(outcome)
            .bind(reason)
            .bind(by)
            .execute(&x.pool)
            .await
            .unwrap();
            assert_eq!(
                x.canceled(&child).await,
                Some(want),
                "{outcome:?} {reason:?} {by:?}"
            );
            assert_eq!(x.canceled(&root).await, Some(false));
        }
    }
}

/// 위임자가 `turn.cancel` 로 멈춘 턴의 일은 취소로 읽힌다. 위임자의 일은 그대로다.
#[tokio::test]
async fn a_turn_stopped_by_its_delegator_reads_as_canceled() {
    use harkroom_server::core::relay_link::{LinkHooks, RelayLink, db_assign_check};
    use std::sync::Arc;
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, _) = x.started(&x.a, None).await;
    let m = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    let child = x.stamped(&m, &second, "team_delegated").await.unwrap();
    let l = x.lease_of(&second, &m).await;

    let hub = harkroom_server::core::relay::RelayHub::new(None);
    let link = RelayLink::spawn(
        hub.clone(),
        harkroom_server::core::operator_hub::OperatorHub::new(),
        db_assign_check(x.pool.clone()),
        LinkHooks::default(),
    );
    let rc = harkroom_server::core::relay_routes::RelayCore::new(
        x.pool.clone(),
        x.pool.clone(),
        Arc::new(harkroom_server::trust_proxy::TrustProxy::None),
        link,
        None,
        harkroom_server::core::ws::Timing::from_env(),
        harkroom_server::core::turn_settle::settle_hook(x.pool.clone()),
    );
    let (tx, mut stopped) = tokio::sync::mpsc::unbounded_channel();
    hub.add_runner(
        &second.id,
        Arc::new(move |f: &Value| f["type"] != "session.cancel" || tx.send(()).is_ok()),
    );
    let sid = "00000000-0000-4000-8000-000000000016";
    let frame = |v: Value| hub.on_runner_frame(&second.id, v.as_object().unwrap());
    frame(
        json!({ "type": "announce", "caps": ["cancel", "cancel_ack"], "sessions": [{
        "sessionId": sid, "agentAccountId": second.id, "channelId": x.ch, "threadRootId": head,
        "harness": "claude", "mode": "mention", "causeMessageId": m, "startedAt": "2026-12-26T00:00:00.000Z" }] }),
    );
    let args = json!({ "channelId": x.ch, "threadRootId": head });
    // 멈춤을 받은 러너의 차례: 끝맺는 글, 턴 끝, 확인.
    let runner = async {
        stopped.recv().await.unwrap();
        let fail = json!({ "channelId": x.ch, "threadRootId": head, "body": "stopped", "retryable": false });
        let out = answer_fail(&x.st, &second, &fail, Some(&m), None, true)
            .await
            .expect("fail not posted");
        x.last_post(&second, &head, &out).await;
        x.end(&l).await;
        frame(json!({ "type": "session.cancel.ack", "sessionId": sid, "reached": true }));
    };
    let (out, ()) = tokio::join!(
        harkroom_server::core::mcp::turn_cancel::answer(&x.pool, &rc, &x.bot, &args),
        runner
    );
    assert!(out.unwrap().contains("confirmed"));
    let outcome: Option<String> = sqlx::query_scalar(
        "select outcome from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(x.delegation_of(&m).await)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(
        outcome.as_deref(),
        Some("failed"),
        "끝맺는 글이 의무를 닫았어야 한다"
    );
    assert_eq!(x.canceled(&child).await, Some(true));
    assert_eq!(
        x.canceled_via(&child).await.as_deref(),
        Some("delegator_stop")
    );
    assert_eq!(x.canceled(&root).await, Some(false));
}

/// 멈춤 카드로 목적을 닫으면 그 목적의 일과, 카드를 부른 턴의 일이 취소로 읽힌다. 다른 사람이 시킨 턴의 일은 그대로다. 「계속」은 아무것도 적지 않는다.
#[tokio::test]
async fn closing_a_goal_cancels_its_work() {
    use harkroom_server::core::objective_stall::{OPTION_CLOSE, OPTION_CONTINUE, on_answer};
    let Some(x) = world().await else { return };
    for (same_person, option) in [
        (true, OPTION_CLOSE),
        (false, OPTION_CLOSE),
        (true, OPTION_CONTINUE),
    ] {
        let (head, root, l) = x.started(&x.a, None).await;
        x.end(&l).await;
        let who = if same_person { &x.a } else { &x.b };
        let (_, last, l) = x.started(who, Some(&head)).await;
        x.end(&l).await;
        let goal: String = sqlx::query_scalar(
            "with n as (select gen_random_uuid() as id) \
             insert into work (id, root_id, channel_id, thread_root_id, source_message_id, assignee_account_id, title) \
             select n.id, n.id, $1::uuid, $2::uuid, $2::uuid, $3::uuid, 'goal' from n returning id::text",
        )
        .bind(&x.ch)
        .bind(&head)
        .bind(&x.bot.id)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        sqlx::query("insert into work_event (work_id, kind, payload) values ($1::uuid, 'loop.stalled', jsonb_build_object('leaseId', $2::text))")
            .bind(&goal)
            .bind(&l)
            .execute(&x.pool)
            .await
            .unwrap();
        let card: String = sqlx::query_scalar(
            "insert into message (channel_id, author_id, kind, body, thread_root_id) \
             values ($1::uuid, $2::uuid, 'user', 'stalled', $3::uuid) returning id::text",
        )
        .bind(&x.ch)
        .bind(&x.bot.id)
        .bind(&head)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        let mut c = x.pool.acquire().await.unwrap();
        on_answer(&mut c, &card, &goal, option, &x.a.0.id)
            .await
            .unwrap();
        drop(c);
        let closed = option == OPTION_CLOSE;
        assert_eq!(x.canceled(&root).await, Some(closed));
        assert_eq!(x.canceled(&last).await, Some(closed && same_person));
        assert_eq!(
            x.canceled_via(&root).await.as_deref(),
            closed.then_some("goal_close")
        );
    }
}

/// 일에 묶은 위임장으로 본 머지 판정(기록만, `core::auth_work_shadow`) 도우미.
impl World {
    async fn run(&self, sql: &'static str, binds: &[&str]) {
        let mut q = sqlx::query(sql);
        for b in binds {
            q = q.bind(*b);
        }
        q.execute(&self.pool).await.unwrap();
    }

    /// A 가 `who` 에게 준 7일 머지 허락.
    async fn grant(&self, who: &Account) {
        self.run(
            "insert into account_grant (account_id, capability, scope, granted_by, expires_at) \
             values ($1::uuid, 'repo.merge', 'repo:o/r', $2::uuid, now() + interval '7 days')",
            &[&who.id, &self.a.0.id],
        )
        .await;
    }

    /// 임대 `lease` 로 도는 `who` 의 머지를 새 판정으로 본다 — (닫은 까닭, 사실).
    async fn judged(&self, who: &Account, lease: &str) -> (Option<&'static str>, Seen) {
        self.judged_after(who, lease, None).await
    }

    async fn judged_after(
        &self,
        who: &Account,
        lease: &str,
        used: Option<&str>,
    ) -> (Option<&'static str>, Seen) {
        let (closed, seen) = auth_work_shadow::judge(&self.pool, &facts(who, lease, used))
            .await
            .unwrap();
        (closed.map(|c| c.code()), seen)
    }

    /// 그 출처로 `who` 에게 가장 나중에 선 깨움의 글.
    async fn woken_by(&self, who: &Account, origin: &str) -> String {
        sqlx::query_scalar(
            "select message_id::text from wake where account_id = $1::uuid and origin = $2 \
              order by created_at desc limit 1",
        )
        .bind(&who.id)
        .bind(origin)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn stops(&self) -> Vec<(String, i64)> {
        sqlx::query_as(auth_work_shadow::STOPS_SQL)
            .bind("2000-01-01T00:00:00Z")
            .bind("2100-01-01T00:00:00Z")
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }
}

fn facts(who: &Account, lease: &str, used: Option<&str>) -> MergeFacts {
    MergeFacts {
        agent: who.id.clone(),
        channel: None,
        thread: None,
        lease: lease.into(),
        verdict: "no_mandate_line".into(),
        approval: false,
        used_line: used.map(str::to_owned),
        repo: "o/r".into(),
        pr: Some(7),
        head: Some(HEAD.into()),
        gh_user: None,
    }
}

/// 사람이 시킨 일의 감시로 깬 턴은 뿌리의 위임장을 찾는다. 멈추면 닫히고, 위임장이 끝나면 뒤에 선 위임장으로 되살아나지 않는다.
#[tokio::test]
async fn a_watch_turn_finds_the_mandate_of_its_root() {
    let Some(x) = world().await else { return };
    x.grant(&x.bot).await;
    let (head, root, l) = x.started(&x.a, None).await;
    let w = x.watch(&x.bot, 50, &head, Some(&l)).await;
    x.end(&l).await;
    x.merged(&x.bot, &w).await;
    let line = x.woken_by(&x.bot, "pr_watch").await;
    let l = x.lease(&line).await;
    let (closed, seen) = x.judged(&x.bot, &l).await;
    assert_eq!(closed, None, "{seen:?}");
    assert_eq!(seen.root, Some(root.clone()));
    assert_eq!(seen.requester, Some(x.a.0.id.clone()));
    assert_eq!(seen.others_spoke, Some(false));
    assert_eq!(seen.line_named, Some(true));
    let e = auth_work_shadow::compare(&x.pool, facts(&x.bot, &l, None)).await;
    let d = e.detail.unwrap();
    assert_eq!((d["branch"].as_str(), e.value), (Some("new_only"), Some(0)));

    // 턴이 선 뒤 시킨 사람의 글은 세지 않고, 다른 사람의 글은 센다. 판정은 그대로다.
    x.say(&x.a, Some(&head), "one more thing").await;
    assert_eq!(x.judged(&x.bot, &l).await.1.others_spoke, Some(false));
    x.say(&x.b, Some(&head), "hello").await;
    let (closed, seen) = x.judged(&x.bot, &l).await;
    assert_eq!((closed, seen.others_spoke), (None, Some(true)));

    // 끝난 위임장 앞에 만든 뿌리는 새 위임장을 얻지 않는다. 끝낸 뒤 시킨 일은 얻는다.
    x.run(
        "update mandate set ended_at = now(), end_reason = 'owner' where root_message_id = $1::uuid",
        &[&head],
    )
    .await;
    x.run(
        "insert into mandate (owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
         values ($1::uuid, $1::uuid, $2::uuid, $3::uuid, $2::uuid)",
        &[&x.a.0.id, &head, &x.ch],
    )
    .await;
    let (closed, seen) = x.judged(&x.bot, &l).await;
    assert_eq!(closed, Some("ended_before"));
    assert_eq!(seen.end_reason.as_deref(), Some("owner"));
    x.end(&l).await;
    let (_, _, l) = x.started(&x.a, Some(&head)).await;
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
}

/// 다른 사람의 글, 글로만 불린 에이전트, 다른 소유자가 낀 사슬은 닫힌다. 같은 소유자에게 넘긴 일은 다른 채널이어도 열린다.
#[tokio::test]
async fn a_merge_stays_with_the_people_and_owners_of_the_work() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let theirs = agent(&x.pool, "aw-theirs", &x.b.0).await;
    for a in [&x.bot, &second, &theirs] {
        x.grant(a).await;
    }
    let (head, _, l) = x.started(&x.a, None).await;
    assert_eq!(x.judged(&x.bot, &l).await.0, None);

    let called = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "none")
        .await;
    let l2 = x.lease_of(&second, &called).await;
    assert_eq!(x.judged(&second, &l2).await.0, Some("not_assignee"));
    x.end(&l2).await;

    let far: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('aw-far', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let far_head: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
    )
    .bind(&far)
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let given = x
        .call(&x.bot, Some(&head), &far, &far_head, "aw-second", "report")
        .await;
    let l2 = x.lease_of(&second, &given).await;
    let (closed, seen) = x.judged(&second, &l2).await;
    assert_eq!(closed, None, "{seen:?}");
    assert_eq!((seen.depth, seen.other_thread), (Some(2), Some(true)));
    // 가운데 에이전트의 소유자가 바뀌면 만들 때의 값이 맞아도 닫힌다.
    x.run(
        "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid",
        &[&x.bot.id, &x.b.0.id],
    )
    .await;
    assert_eq!(x.judged(&second, &l2).await.0, Some("other_owner"));
    x.run(
        "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid",
        &[&x.bot.id, &x.a.0.id],
    )
    .await;
    x.end(&l2).await;

    let given = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-theirs", "report")
        .await;
    let l3 = x.lease_of(&theirs, &given).await;
    assert_eq!(x.judged(&theirs, &l3).await.0, Some("other_owner"));
    x.end(&l3).await;
    x.end(&l).await;

    let (_, _, l) = x.started(&x.b, Some(&head)).await;
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("other_delegator"));
}

/// 모르는 값은 닫는다 — 안 적힌 출처, 만들 때의 소유자, 취소를 적기 전에 생긴 일, 끊긴 사슬, 꺼진 시킨 사람.
#[tokio::test]
async fn a_merge_is_closed_when_the_work_is_not_fully_known() {
    let Some(x) = world().await else { return };
    x.grant(&x.bot).await;
    let (head, root, l) = x.started(&x.a, None).await;
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
    for (spoil, restore, want) in [
        (
            "update auth_work set created_at = created_at - interval '10 years' where id = $1::uuid",
            "update auth_work set created_at = created_at + interval '10 years' where id = $1::uuid",
            "too_old",
        ),
        (
            "update auth_work set assignee_owner_id = null where id = $1::uuid",
            "update auth_work set assignee_owner_id = (select owner_account_id from agent_config where account_id = assignee_account_id) where id = $1::uuid",
            "owner_unknown",
        ),
        (
            "update account set disabled_at = now() where id = (select requester_account_id from auth_work where id = $1::uuid)",
            "update account set disabled_at = null where id = (select requester_account_id from auth_work where id = $1::uuid)",
            "requester_gone",
        ),
        (
            "update account_grant set scope = 'repo:o/other' where $1::uuid is not null",
            "update account_grant set scope = 'repo:o/r' where $1::uuid is not null",
            "no_line",
        ),
    ] {
        x.run(spoil, &[&root]).await;
        assert_eq!(x.judged(&x.bot, &l).await.0, Some(want));
        x.run(restore, &[&root]).await;
        assert_eq!(x.judged(&x.bot, &l).await.0, None, "{want}");
    }
    // 한 번짜리 줄 — 지금 판정이 방금 썼으면 쓰기 전으로 본다.
    x.run(
        "delete from account_grant where $1::uuid is not null",
        &[&root],
    )
    .await;
    x.run(
        "insert into mandate_line (mandate_id, cap, scope, limits, granted_by, via, used_count) \
         select m.id, 'merge', 'repo:o/r', '{\"uses\": 1}', $2::uuid, 'button', 1 from mandate m where m.root_message_id = $1::uuid",
        &[&head, &x.a.0.id],
    )
    .await;
    let line: String = sqlx::query_scalar("select id::text from mandate_line")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("no_line"));
    let (closed, seen) = x.judged_after(&x.bot, &l, Some(&line)).await;
    assert_eq!((closed, seen.line_named), (None, Some(false)));

    x.run(
        "update wake set auth_work_id = null, origin = 'unrecorded' where message_id = $1::uuid",
        &[&head],
    )
    .await;
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("unrecorded"));
    x.run(
        "update wake set origin = 'human_post' where message_id = $1::uuid",
        &[&head],
    )
    .await;
    x.run("delete from auth_work where id = $1::uuid", &[&root])
        .await;
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("broken"));
}

/// 일이 빈 턴은 까닭을 이름으로 남긴다. 나중 일이 취소돼 막힌 앞선 감시도 가른다.
#[tokio::test]
async fn blank_and_blocked_turns_are_told_apart() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, l) = x.started(&x.a, None).await;
    // A 의 일로 세운 카드에 B 가 답했다.
    let card = x.ask(&head, &head).await;
    // 글로 불린 에이전트가 세운 카드에 A 가 답했다.
    let called = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "none")
        .await;
    let l2 = x.lease_of(&second, &called).await;
    let args = json!({ "channelId": x.ch, "threadRootId": head, "body": "which?",
        "options": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }] });
    let out = answer_plain(
        &x.pool,
        Some(&x.st),
        &second,
        &args,
        Some(&called),
        None,
        true,
    )
    .await
    .expect("card not posted");
    let theirs = x.last_post(&second, &head, &out).await;
    x.end(&l2).await;
    x.end(&l).await;
    x.answer(&card, &x.b.0.id).await;
    let l = x.lease(&card).await;
    let (closed, seen) = x.judged(&x.bot, &l).await;
    assert_eq!(
        (closed, seen.blank.as_deref()),
        (Some("no_work"), Some("card_other_person"))
    );
    x.end(&l).await;
    x.answer(&theirs, &x.a.0.id).await;
    let l2 = x.lease_of(&second, &theirs).await;
    let (_, seen) = x.judged(&second, &l2).await;
    assert_eq!(seen.blank.as_deref(), Some("card_by_called"));
    x.end(&l2).await;

    // 같은 갈래의 두 턴이 한 감시를 걸었고, 나중 턴의 일이 취소됐다.
    let (first, _, l) = x.started(&x.a, Some(&head)).await;
    let w = x.watch(&x.bot, 60, &head, Some(&l)).await;
    x.end(&l).await;
    let (later, work, l) = x.started(&x.a, Some(&head)).await;
    assert_ne!(first, later);
    assert_eq!(x.watch(&x.bot, 60, &head, Some(&l)).await, w);
    assert_eq!(x.stop(&x.bot, &head, &later).await, None);
    x.end(&l).await;
    x.merged(&x.bot, &w).await;
    let line = x.woken_by(&x.bot, "pr_watch").await;
    let l = x.lease(&line).await;
    let (closed, seen) = x.judged(&x.bot, &l).await;
    assert_eq!((closed, seen.work), (Some("canceled"), Some(work)));
    assert_eq!(seen.older_watch, Some(true));
}

/// 멈춤의 감사 줄마다 취소·까닭이 있는지 — 되풀이와 터미널은 따로 세고, 아무것도 없는 멘션 턴만 `missing` 이다.
#[tokio::test]
async fn stops_are_matched_with_what_was_written() {
    let Some(x) = world().await else { return };
    let (head, _, l) = x.started(&x.a, None).await;
    let stopped = async |sid: &str, mode: &str, cause: &str, via: &str| {
        let mut d = json!({ "sessionId": sid, "threadRootId": head, "causeMessageId": cause, "mode": mode });
        if !via.is_empty() {
            d["via"] = json!(via);
        }
        x.run(
            "insert into audit_log (action, target, detail) values ('agent.turn.canceled', $1, $2::jsonb)",
            &[&x.bot.id, &d.to_string()],
        )
        .await;
    };
    stopped("s1", "mention", &head, "").await;
    assert_eq!(x.stops().await, [("missing".to_owned(), 1)]);
    assert_eq!(x.stop(&x.bot, &head, &head).await, None);
    x.end(&l).await;
    stopped("s1", "mention", &head, "").await;
    stopped("s2", "terminal", "", "").await;
    stopped("s3", "mention", &head, "delegator").await;
    // 일을 모르는 턴 — 까닭이 측정에 남은 것과, 둘 다 없는 것.
    let lost = "00000000-0000-4000-8000-000000000001";
    stopped("s4", "mention", lost, "requester").await;
    harkroom_server::core::measure::record_with(
        &x.pool,
        wake_origin::unmarked_event(
            &x.bot.id,
            &x.ch,
            &head,
            lost,
            StopVia::Person,
            Unmarked::NoLease,
        ),
    )
    .await;
    stopped("s5", "mention", "00000000-0000-4000-8000-000000000002", "").await;
    let want = [
        ("by_delegation", 1),
        ("marked", 1),
        ("missing", 1),
        ("repeat", 1),
        ("terminal", 1),
        ("unmarked:no_lease", 1),
    ];
    assert_eq!(x.stops().await, want.map(|(b, n)| (b.to_owned(), n)));
}

/// 되풀이는 사람의 멈춤끼리만 센다.
#[tokio::test]
async fn repeats_are_counted_among_a_persons_own_stops() {
    let Some(x) = world().await else { return };
    let (head, _, _) = x.started(&x.a, None).await;
    for (via, want) in [
        ("cancel_down", vec![("by_delegation", 1)]),
        ("requester", vec![("by_delegation", 1), ("missing", 1)]),
        (
            "requester",
            vec![("by_delegation", 1), ("missing", 1), ("repeat", 1)],
        ),
    ] {
        let d = json!({ "sessionId": "s1", "threadRootId": head, "causeMessageId": head, "mode": "mention", "via": via });
        x.run(
            "insert into audit_log (action, target, detail) values ('agent.turn.canceled', $1, $2::jsonb)",
            &[&x.bot.id, &d.to_string()],
        )
        .await;
        let want: Vec<_> = want.into_iter().map(|(b, n)| (b.to_owned(), n)).collect();
        assert_eq!(x.stops().await, want, "{via}");
    }
}

/// 까닭을 먼저 보고, 취소는 멈춘 때에 가까운 것만 친다.
#[tokio::test]
async fn a_mark_counts_only_near_the_stop() {
    let Some(x) = world().await else { return };
    let (head, root, _) = x.started(&x.a, None).await;
    let d = json!({ "sessionId": "s1", "threadRootId": head, "causeMessageId": head, "mode": "mention" });
    x.run(
        "insert into audit_log (action, target, detail) values ('agent.turn.canceled', $1, $2::jsonb)",
        &[&x.bot.id, &d.to_string()],
    )
    .await;
    let cancel_after = async |gap: &str| {
        x.run(
            "update auth_work set canceled_at = now() + $2::interval, canceled_by_account_id = requester_account_id, \
                    canceled_via = 'goal_close' where id = $1::uuid",
            &[&root, gap],
        )
        .await;
    };
    cancel_after("1 minute").await;
    assert_eq!(x.stops().await, [("marked".to_owned(), 1)]);
    cancel_after("11 minutes").await;
    assert_eq!(x.stops().await, [("missing".to_owned(), 1)]);
    cancel_after("1 minute").await;
    for (via, want) in [
        (StopVia::Delegator, "marked"),
        (StopVia::Person, "unmarked:split"),
    ] {
        harkroom_server::core::measure::record_with(
            &x.pool,
            wake_origin::unmarked_event(&x.bot.id, &x.ch, &head, &head, via, Unmarked::Split),
        )
        .await;
        assert_eq!(x.stops().await, [(want.to_owned(), 1)]);
    }
}

/// 권한 카드의 [이 일의 스레드에 더하기](`core::card_work`) 도우미.
impl World {
    /// 임대 `lease` 로 도는 `who` 의 머지가 막혔고, 그 거절로 카드를 세운다 — (카드, 요청).
    async fn refused_card(
        &self,
        who: &Account,
        ch: &str,
        root: &str,
        cause: &str,
        lease: &str,
    ) -> (String, String) {
        let denial: String = sqlx::query_scalar(
            "insert into merge_denial(agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, expires_at, reason) \
             values ($1::uuid, 'repo:o/r', 7, $2, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour', 'no_mandate_line') returning id::text",
        )
        .bind(&who.id)
        .bind(HEAD)
        .bind(ch)
        .bind(root)
        .bind(lease)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let args = json!({ "channelId": ch, "threadRootId": root, "body": "merge?", "mergeDenialId": denial,
            "options": [{ "id": "a", "label": "A" }, { "id": "b", "label": "B" }] });
        let out = answer_plain(
            &self.pool,
            Some(&self.st),
            who,
            &args,
            Some(cause),
            None,
            true,
        )
        .await
        .expect("card not raised");
        sqlx::query_as(
            "select card_message_id::text, id::text from permission_request where denial_id = $1::uuid",
        )
        .bind(&denial)
        .fetch_one(&self.pool)
        .await
        .unwrap_or_else(|e| panic!("{e}: {out}"))
    }

    async fn meta(&self, card: &str) -> Value {
        sqlx::query_scalar("select meta from message where id = $1::uuid")
            .bind(card)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// `actor` 가 `option` 을 누른다 — 거절이면 그 코드, 됐으면 `granted`.
    async fn press(&self, agent: &Account, request: &str, actor: &str, option: &str) -> String {
        self.press_from(agent, request, actor, option, "card").await
    }

    /// `from` 은 누른 자리 — `card`(원래 카드)·`bundle`·`mirror`·`chat`.
    async fn press_from(
        &self,
        agent: &Account,
        request: &str,
        actor: &str,
        option: &str,
        from: &str,
    ) -> String {
        use harkroom_server::core::decide_approve::{ApproveArgs, ApproveOutcome, decide_approve};
        use harkroom_server::core::decide_core::ChatVia;
        let at = |k: &str| (from == k).then_some(request);
        let args = ApproveArgs {
            agent_id: &agent.id,
            request_id: request,
            actor_id: actor,
            option,
            has_once: false,
            once: None,
            bundle_message_id: at("bundle"),
            mirror_message_id: at("mirror"),
            chat: at("chat").map(|message_id| ChatVia {
                message_id,
                target: None,
            }),
        };
        match decide_approve(&self.pool, args).await.unwrap() {
            ApproveOutcome::Granted { .. } => "granted".into(),
            ApproveOutcome::Refused { code, .. } => code.into(),
            ApproveOutcome::HandToTs => "ts".into(),
        }
    }

    async fn seen_by(&self, agent: &Account, request: &str, viewer: &str) -> Value {
        let mut c = self.pool.acquire().await.unwrap();
        card_work::view(&mut c, &agent.id, request, viewer, true)
            .await
            .unwrap()
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    async fn switch_on(&self) {
        use harkroom_server::core::{decide_approve, decide_owner_notice};
        assert!(decide_approve::check_mandate_core(&self.pool).await);
        assert!(decide_approve::approve_pool(&self.pool).await.is_some());
        decide_owner_notice::set_owner_notice_core(true);
        card_work::enable_merge(self.pool.clone());
    }
}

fn options(meta: &Value) -> Vec<&str> {
    meta["ask"]["options"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect()
}

/// 켜기 전에는 지금까지의 카드 그대로다 — 표지도 새 선택지도 없고, 새 선택지로 답해도 아무것도 쓰지 않는다.
#[tokio::test]
async fn a_card_is_unchanged_until_merges_are_judged_by_work() {
    let Some(x) = world().await else { return };
    let (head, _, l) = x.started(&x.a, None).await;
    let (card, req) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
    let meta = x.meta(&card).await;
    assert_eq!(options(&meta), ["approve_mandate", "deny"]);
    assert!(meta["permissionRequest"].get("work").is_none());
    assert_eq!(
        x.press(&x.bot, &req, &x.a.0.id, "approve_work").await,
        "bad_decision"
    );
    assert_eq!(x.count("select count(*) from mandate_line").await, 0);
}

/// 하위 일(다른 채널)의 카드로 뿌리에 더한다. 카드에는 뿌리의 이름·채널이 없고, 뿌리를 시킨 사람만 더하며, 주인이 더한 줄은 그 일을 맡은 에이전트 모두가 쓴다.
#[tokio::test]
async fn a_card_of_a_handed_piece_adds_to_the_root() {
    let Some(x) = world().await else { return };
    x.switch_on().await;
    let second = x.agent_named("aw-second").await;
    // 뿌리는 A 만 보는 채널에서 시작한다.
    x.run(
        "update channel set visibility = 'private' where id = $1::uuid",
        &[&x.ch],
    )
    .await;
    x.run(
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid), ($1::uuid, $3::uuid) on conflict do nothing",
        &[&x.ch, &x.a.0.id, &x.bot.id],
    )
    .await;
    let (head, root, l) = x.started(&x.a, None).await;
    let far: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('aw-far', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let far_head: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
    )
    .bind(&far)
    .bind(&x.b.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let given = x
        .call(&x.bot, Some(&head), &far, &far_head, "aw-second", "report")
        .await;
    let l2 = x.lease_of(&second, &given).await;
    assert_eq!(x.judged(&second, &l2).await.0, Some("no_line"));
    let (card, req) = x.refused_card(&second, &far, &far_head, &given, &l2).await;
    let meta = x.meta(&card).await;
    assert_eq!(options(&meta), ["approve_work", "deny"]);
    // `laneOrigin` 은 모든 에이전트 글에 붙는 출처 id 다. 카드가 싣는 두 칸에는 뿌리를 가리키는 값이 없다.
    for part in [&meta["permissionRequest"], &meta["ask"]] {
        let text = part.to_string();
        for id in [&x.ch, &head, &root] {
            assert!(!text.contains(id.as_str()), "{text}");
        }
    }

    // 뿌리를 못 보는 B 에게는 이름도 버튼도 없고, 눌러도 막힌다. 까닭은 뿌리를 드러내지 않는다.
    let b = x.seen_by(&second, &req, &x.b.0.id).await;
    assert_eq!(b, card_work::hidden());
    let a = x.seen_by(&second, &req, &x.a.0.id).await;
    assert_eq!(
        (&a["visible"], &a["canAdd"], &a["open"]),
        (&json!(true), &json!(true), &json!(true))
    );
    assert_eq!(a["messageId"], json!(head));
    assert_eq!(a["name"], json!("go"));
    assert_eq!(a["everyone"], json!(true));
    // 볼 수는 있어도 시키지 않은 사람에게는 버튼이 없다.
    x.run(
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&x.ch, &x.b.0.id],
    )
    .await;
    let b = x.seen_by(&second, &req, &x.b.0.id).await;
    assert_eq!((&b["visible"], &b["canAdd"]), (&json!(true), &json!(false)));
    assert_eq!(b["why"], "not_requester");
    // 호출 범위로 정할 수 있는 사람이어도 시킨 사람이 아니면 더하지 못한다.
    let no = x.press(&second, &req, &x.b.0.id, "approve_work").await;
    assert!(matches!(no.as_str(), "not_requester" | "forbidden"), "{no}");
    // 시킨 사람이어도 어느 일인지 보이지 않는 자리(묶음·거울·글)에서는 더하지 못한다.
    for from in ["bundle", "mirror", "chat"] {
        let no = x
            .press_from(&second, &req, &x.a.0.id, "approve_work", from)
            .await;
        assert_eq!(no, "bad_decision", "{from}");
    }
    let pending = "select count(*) from permission_request where status = 'pending'";
    assert_eq!(x.count(pending).await, 1);
    // 옛 승인으로는 이 카드를 정할 수 없다.
    for old in ["approve", "approve_mandate", "approve_new_mandate"] {
        assert_eq!(
            x.press(&second, &req, &x.a.0.id, old).await,
            "bad_decision",
            "{old}"
        );
    }
    assert_eq!(
        x.count(
            "select (select count(*) from mandate_line) + (select count(*) from account_grant)"
        )
        .await,
        0
    );

    assert_eq!(
        x.press(&second, &req, &x.a.0.id, "approve_work").await,
        "granted"
    );
    let (at, agents, cap): (String, Option<Vec<String>>, String) = sqlx::query_as(
        "select m.root_message_id::text, l.agent_ids::text[], l.cap from mandate_line l join mandate m on m.id = l.mandate_id",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!((at, agents, cap.as_str()), (head.clone(), None, "merge"));
    assert_eq!(x.count("select count(*) from account_grant").await, 0);
    let meta = x.meta(&card).await;
    assert_eq!(meta["permissionRequest"]["status"], "granted");
    assert!(!meta["permissionRequest"].to_string().contains(&x.ch));
    assert_eq!(
        meta["permissionRequest"]["work"],
        json!({ "everyone": true })
    );
    // 머지 판정이 그 줄을 찾는다. 같은 일의 다른 에이전트도 쓴다.
    assert_eq!(x.judged(&second, &l2).await.0, None);
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
    x.end(&l2).await;

    // 주인이 다른 에이전트가 낀 일과, 글로만 불린 에이전트는 줄이 비어 있어도 쓰지 못한다.
    let theirs = agent(&x.pool, "aw-theirs", &x.b.0).await;
    let given = x
        .call(&x.bot, Some(&head), &far, &far_head, "aw-theirs", "report")
        .await;
    let l3 = x.lease_of(&theirs, &given).await;
    assert_eq!(x.judged(&theirs, &l3).await.0, Some("other_owner"));
    let other = agent(&x.pool, "aw-other", &x.a.0).await;
    let called = x
        .call(&x.bot, Some(&head), &far, &far_head, "aw-other", "none")
        .await;
    let l4 = x.lease_of(&other, &called).await;
    assert_eq!(x.judged(&other, &l4).await.0, Some("not_assignee"));
    // 맡은 일이 열려 있는 담당은 글로 불려도 자기 일로 돌아가 그대로 쓴다.
    let called = x
        .call(&x.bot, Some(&head), &far, &far_head, "aw-second", "none")
        .await;
    let l5 = x.lease_of(&second, &called).await;
    assert_eq!(x.judged(&second, &l5).await.0, None);
}

/// 위에서 준 허락을 빼거나 뿌리의 위임장이 끝나거나 일이 멈추면, 넘겨받은 에이전트의 머지도 그때부터 닫힌다.
#[tokio::test]
async fn what_reaches_a_handed_piece_ends_with_the_root() {
    let Some(x) = world().await else { return };
    x.switch_on().await;
    let base = x.revoke_base().await;
    let second = x.agent_named("aw-second").await;
    for (how, want) in [
        ("revoke", "no_line"),
        ("end", "ended_before"),
        ("stop", "canceled"),
    ] {
        let (head, root, l) = x.started(&x.a, None).await;
        let (_, req) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
        assert_eq!(
            x.press(&x.bot, &req, &x.a.0.id, "approve_work").await,
            "granted"
        );
        let given = x
            .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
            .await;
        let l2 = x.lease_of(&second, &given).await;
        assert_eq!(x.judged(&second, &l2).await.0, None, "{how}");
        match how {
            "revoke" => assert_eq!(x.unadd(&base, &x.a.1, &req).await.0, 200),
            "end" => {
                x.run(
                    "update mandate set ended_at = now(), end_reason = 'owner' where root_message_id = $1::uuid",
                    &[&head],
                )
                .await
            }
            _ => {
                x.run(
                    "update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid",
                    &[&root, &x.a.0.id],
                )
                .await
            }
        }
        assert_eq!(x.judged(&second, &l2).await.0, Some(want), "{how}");
        x.end(&l2).await;
        x.end(&l).await;
    }
}

/// 카드가 선 뒤 일이 멈췄거나 위임이 끝났으면 버튼이 없고 눌러도 닫힌다. 그런 턴이 새로 세우는 카드에는 [이번 한 번]만 남는다.
#[tokio::test]
async fn a_stopped_or_ended_work_takes_nothing() {
    let Some(x) = world().await else { return };
    x.switch_on().await;
    let (head, root, l) = x.started(&x.a, None).await;
    let (card, req) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
    assert_eq!(options(&x.meta(&card).await), ["approve_work", "deny"]);
    x.run(
        "update mandate set ended_at = now(), end_reason = 'owner' where root_message_id = $1::uuid",
        &[&head],
    )
    .await;
    let v = x.seen_by(&x.bot, &req, &x.a.0.id).await;
    assert_eq!((&v["canAdd"], &v["open"]), (&json!(false), &json!(false)));
    assert_eq!(v["why"], "closed");
    assert_eq!(
        x.press(&x.bot, &req, &x.a.0.id, "approve_work").await,
        "work_closed"
    );
    assert_eq!(x.count("select count(*) from mandate_line").await, 0);
    assert_eq!(x.count("select count(*) from mandate").await, 1);

    let (card, _) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
    let meta = x.meta(&card).await;
    assert_eq!(options(&meta), ["deny"]);
    let limits = meta["permissionRequest"]["line"]["limits"]
        .as_object()
        .unwrap();
    assert_eq!(limits.keys().collect::<Vec<_>>(), ["approve_once"]);

    // 새로 시킨 일은 새 위임장을 얻지만, 멈추면 이미 선 카드도 닫힌다.
    x.end(&l).await;
    let (m, w, l) = x.started(&x.a, Some(&head)).await;
    let (_, req) = x.refused_card(&x.bot, &x.ch, &head, &m, &l).await;
    assert_ne!(w, root);
    x.run(
        "update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid",
        &[&w, &x.a.0.id],
    )
    .await;
    assert_eq!(
        x.press(&x.bot, &req, &x.a.0.id, "approve_work").await,
        "work_closed"
    );
}

/// 뿌리 스레드에 위임장이 없으면 시킨 사람이 더할 때 그 스레드에 세운다. 세운 위임장은 머지 판정이 찾는 것이다.
#[tokio::test]
async fn adding_starts_a_mandate_on_the_root_thread() {
    let Some(x) = world().await else { return };
    x.switch_on().await;
    let (head, _, l) = x.started(&x.a, None).await;
    x.run(
        "update message set mandate_id = null where mandate_id is not null",
        &[],
    )
    .await;
    x.run(
        "update secret_turn_lease set mandate_id = null where mandate_id is not null",
        &[],
    )
    .await;
    x.run("delete from mandate", &[]).await;
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("no_mandate"));
    let (card, req) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
    assert_eq!(options(&x.meta(&card).await), ["approve_work", "deny"]);
    let v = x.seen_by(&x.bot, &req, &x.a.0.id).await;
    assert_eq!((&v["canAdd"], &v["why"]), (&json!(true), &Value::Null));
    // 시한이 지난 요청에서 시킨 본인에게 「시킨 사람만」이라고 말하지 않는다.
    let until = async |gap: &str| {
        x.run(
            "update permission_request set expires_at = now() + $2::interval where id = $1::uuid",
            &[&req, gap],
        )
        .await;
    };
    until("-1 minute").await;
    let v = x.seen_by(&x.bot, &req, &x.a.0.id).await;
    assert_eq!(
        (&v["canAdd"], &v["why"]),
        (&json!(false), &json!("not_pending"))
    );
    until("1 hour").await;
    assert_eq!(
        x.press(&x.bot, &req, &x.a.0.id, "approve_work").await,
        "granted"
    );
    let (at, by): (String, String) = sqlx::query_as(
        "select root_message_id::text, coalesce(delegator_account_id, owner_account_id)::text from mandate",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!((at, by), (head, x.a.0.id.clone()));
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
}

/// 남(B)이 연 스레드에서 A 가 제 에이전트에게 시킨 일 — A 가 워크스페이스 관리자면 카드로 그 스레드에 위임장을 세우고, 아니면 버튼이 없다.
#[tokio::test]
async fn adding_on_anothers_thread_takes_an_admin() {
    let Some(x) = world().await else { return };
    x.switch_on().await;
    let head = x.say(&x.b, None, "hello").await;
    let (m, _, l) = x.started(&x.a, Some(&head)).await;
    assert_eq!(x.count("select count(*) from mandate").await, 0);
    let (card, req) = x.refused_card(&x.bot, &x.ch, &head, &m, &l).await;
    assert_eq!(options(&x.meta(&card).await), ["deny"], "member");
    assert_ne!(
        x.press(&x.bot, &req, &x.a.0.id, "approve_work").await,
        "granted"
    );
    assert_eq!(x.count("select count(*) from mandate").await, 0);

    x.run(
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    x.run(
        "update permission_request set status = 'denied' where id = $1::uuid",
        &[&req],
    )
    .await;
    let (card, req) = x.refused_card(&x.bot, &x.ch, &head, &m, &l).await;
    assert_eq!(options(&x.meta(&card).await), ["approve_work", "deny"]);
    assert_eq!(
        x.press(&x.bot, &req, &x.a.0.id, "approve_work").await,
        "granted"
    );
    let (at, owner): (String, String) =
        sqlx::query_as("select root_message_id::text, owner_account_id::text from mandate")
            .fetch_one(&x.pool)
            .await
            .unwrap();
    assert_eq!((at, owner), (head, x.a.0.id.clone()));
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
}

/// 남(B)이 연 스레드에 A 의 위임장이 서도, 위임장은 A 의 글과 A 의 카드 답에서만 잇는다 — B 의 머리 글로 뜬 턴과 그 글로 켠 자동
/// 진행에는 없다.
#[tokio::test]
async fn a_mandate_on_anothers_thread_follows_only_its_delegator() {
    use harkroom_server::core::mandate_card_thread::mandate_for_card_thread;
    use harkroom_server::core::mcp::plan_auto;
    let Some(x) = world().await else { return };
    x.run(
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    // B 는 부를 수만 있다 — 정할 수도 있으면 B 의 머리 글에 B 가 맡긴 위임장이 먼저 서고, 그것은 빼앗지 않는다.
    x.run(
        "update agent_config set user_decide = false where account_id = $1::uuid",
        &[&x.bot.id],
    )
    .await;
    let head = x.say(&x.b, None, "@aw-bot go").await;
    let mut tx = x.pool.begin().await.unwrap();
    let now: String = sqlx::query_scalar("select now()::text")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let made = mandate_for_card_thread(&mut tx, &x.a.0.id, &x.a.0.id, &x.ch, &head, &now)
        .await
        .unwrap()
        .expect("mandate");
    tx.commit().await.unwrap();
    let mandate = Some(made.mandate_id);
    let of = |lease: String| {
        let pool = x.pool.clone();
        async move {
            sqlx::query_scalar::<_, Option<String>>(
                "select mandate_id::text from secret_turn_lease where id = $1::uuid",
            )
            .bind(lease)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let doc = json!({ "managerId": x.bot.id, "steps": [
        { "id": "s1", "title": "one", "state": "pending", "dependsOn": [] } ] });
    x.run(
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
        &[&head, &x.ch, &doc.to_string()],
    )
    .await;
    let auto = |source: String| {
        let (x, head) = (&x, head.clone());
        async move {
            let args = json!({ "threadRootId": head, "type": "plan",
                "auto": { "until": "s1", "sourceMessageId": source } });
            let out = plan_auto::answer(&x.pool, &x.st, &x.bot, &args)
                .await
                .expect("answered");
            assert!(out.contains("changed"), "{out}");
            sqlx::query_scalar::<_, Option<String>>("select auto_mandate::text from thread_plan")
                .fetch_one(&x.pool)
                .await
                .unwrap()
        }
    };

    let l = x.lease(&head).await;
    assert_eq!(of(l.clone()).await, None, "B 의 머리 글");
    assert_eq!(auto(head.clone()).await, None, "B 의 글로 켠 자동 진행");
    x.end(&l).await;

    let (m, _, l) = x.started(&x.a, Some(&head)).await;
    assert_eq!(of(l.clone()).await, mandate, "A 의 답글");
    assert_eq!(auto(m.clone()).await, mandate, "A 의 글로 켠 자동 진행");
    let card = x.ask(&head, &m).await;
    x.end(&l).await;
    x.answer(&card, &x.a.0.id).await;
    let l = x.lease(&card).await;
    assert_eq!(of(l).await, mandate, "A 의 카드 답");
}

/// 답글로 서는 위임장(`core::mandate_stamp`) 도우미.
impl World {
    /// `who` 가 채널 `ch` 에 세션으로 쓴 글 — 응답이 201 이 아니면 실패한다.
    async fn say_in(
        &self,
        who: &(Account, String),
        ch: &str,
        root: Option<&str>,
        body: &str,
    ) -> String {
        let mut v = json!({ "body": body });
        if let Some(r) = root {
            v["threadRootId"] = json!(r);
        }
        let (s, _, b) = common::send(
            &self.base,
            axum::http::Method::POST,
            &format!("/channels/{ch}/messages"),
            &[
                ("authorization", who.1.as_str()),
                ("content-type", "application/json"),
            ],
            &v.to_string(),
        )
        .await;
        assert_eq!(s.as_u16(), 201, "{b}");
        serde_json::from_str::<Value>(&b).unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// `head` 에서 선 살아 있는 위임장들 — (id, 주인).
    async fn live(&self, head: &str) -> Vec<(String, String)> {
        sqlx::query_as(
            "select id::text, owner_account_id::text from mandate where root_message_id = $1::uuid and ended_at is null",
        )
        .bind(head)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// 글에 적힌 위임장.
    async fn key(&self, msg: &str) -> Option<String> {
        sqlx::query_scalar("select mandate_id::text from message where id = $1::uuid")
            .bind(msg)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn set_key(&self, msg: &str, mandate: Option<&str>) {
        self.run(
            "update message set mandate_id = nullif($2, '')::uuid where id = $1::uuid",
            &[msg, mandate.unwrap_or("")],
        )
        .await;
    }

    async fn active_at(&self, mandate: &str) -> String {
        sqlx::query_scalar("select last_activity_at::text from mandate where id = $1::uuid")
            .bind(mandate)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// A 가 시킨 스레드의 턴에서 봇이 연 다른 스레드 — (앞 스레드, 그 위임장, 새 스레드). 새 머리에는 앞 스레드의 위임장이 적힌다.
    async fn opened_by_bot(&self) -> (String, String, String) {
        let (first, _, l) = self.started(&self.a, None).await;
        let old = self.live(&first).await[0].0.clone();
        let head = self.head_by(&self.bot, &first).await;
        self.end(&l).await;
        assert_eq!(self.key(&head).await, Some(old.clone()));
        assert!(self.live(&head).await.is_empty());
        (first, old, head)
    }

    /// 두 사람(또는 사람과 에이전트)의 DM.
    async fn dm(&self, who: &Account, with: &Account) -> String {
        let ch: String = sqlx::query_scalar(
            "insert into channel(name, kind, visibility, created_by) values ('dm-' || gen_random_uuid(), 'dm', 'private', $1::uuid) returning id::text",
        )
        .bind(&who.id)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        for m in [who, with] {
            self.run(
                "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
                &[&ch, &m.id],
            )
            .await;
        }
        ch
    }

    /// 끝낸 임대를 다시 연다 — 같은 글의 턴이 이어질 때처럼.
    async fn back(&self, lease: &str) {
        self.run(
            "update secret_turn_lease set ended_at = null where id = $1::uuid",
            &[lease],
        )
        .await;
    }

    async fn end_mandate(&self, head: &str, why: &str) {
        self.run(
            "with d as (update mandate set ended_at = now(), end_reason = $2 where root_message_id = $1::uuid and ended_at is null returning id) \
             update mandate_line l set revoked_at = now() from d where l.mandate_id = d.id",
            &[head, why],
        )
        .await;
    }
}

/// 에이전트가 다른 스레드의 일을 하다 연 스레드에 A 가 답하면 그 스레드의 위임장이 선다. 앞 스레드의 줄은 쓰지 못하고 그 활동 시각도 그대로다.
/// 앞서 그 스레드에서 시킨 일도 새 위임장을 찾는다.
#[tokio::test]
async fn a_reply_starts_the_mandate_of_its_own_thread() {
    let Some(x) = world().await else { return };
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let (first, old, head) = x.opened_by_bot().await;
    x.open_line(&first, "{}", "button").await;
    x.tool_line(&first, "{}", "").await;
    let at = x.active_at(&old).await;

    // 위임장 없이 시킨 일을 남긴다.
    let (_, _, l0) = x.started(&x.a, Some(&head)).await;
    x.run(
        "delete from mandate where root_message_id = $1::uuid",
        &[&head],
    )
    .await;
    x.set_key(&head, Some(&old)).await;
    x.end(&l0).await;
    x.back(&l0).await;
    assert_eq!(x.judged(&x.bot, &l0).await.0, Some("no_mandate"));
    x.end(&l0).await;

    let (m, _, l) = x.started(&x.a, Some(&head)).await;
    let live = x.live(&head).await;
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].1, x.a.0.id);
    let new = Some(live[0].0.clone());
    assert_eq!(
        (x.key(&head).await, x.key(&m).await),
        (new.clone(), new.clone())
    );
    assert_eq!(x.active_at(&old).await, at);
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("no_line"));
    assert!(x.rules(&x.bot, &m).await.is_empty());
    let via: String = sqlx::query_scalar(
        "select detail->>'via' from audit_log where action = 'mandate.created' and target = $1",
    )
    .bind(&live[0].0)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(via, "owner_reply");

    // 이 스레드의 줄은 이번 일과 앞서 시킨 일이 모두 찾는다.
    x.open_line(&head, "{}", "button").await;
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
    x.end(&l).await;
    x.back(&l0).await;
    assert_eq!(x.judged(&x.bot, &l0).await.0, None);
    x.end(&l0).await;

    // 다음 답글은 같은 위임장을 잇는다.
    let next = x.say(&x.a, Some(&head), "thanks").await;
    assert_eq!(x.key(&next).await, new);
    assert_eq!(x.live(&head).await, live);
    assert_eq!(x.active_at(&old).await, at);
}

/// 위임장이 끝난 스레드에 답하면 새 위임장이 선다. 새로 시킨 일만 그것을 쓴다 — 끝나기 전의 일과 거기서 넘긴 일, 옛 줄은 그대로 닫혀 있다.
#[tokio::test]
async fn a_reply_after_the_end_carries_only_the_new_work() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for why in ["idle", "owner"] {
        let (head, _, first) = x.started(&x.a, None).await;
        x.open_line(&head, "{}", "button").await;
        assert_eq!(x.judged(&x.bot, &first).await.0, None, "{why}");
        let given = x
            .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
            .await;
        let l2 = x.lease_of(&second, &given).await;
        assert_eq!(x.judged(&second, &l2).await.0, None, "{why}");
        let old = x.live(&head).await[0].0.clone();
        x.end_mandate(&head, why).await;
        x.end(&first).await;

        let (m, _, l) = x.started(&x.a, Some(&head)).await;
        let new = x.live(&head).await[0].0.clone();
        assert_ne!(new, old, "{why}");
        assert_eq!(x.key(&head).await, Some(new.clone()), "{why}");
        assert_eq!(x.key(&m).await, Some(new), "{why}");
        assert_eq!(x.judged(&x.bot, &l).await.0, Some("no_line"), "{why}");
        x.open_line(&head, "{}", "button").await;
        assert_eq!(x.judged(&x.bot, &l).await.0, None, "{why}");
        x.end(&l).await;
        assert_eq!(
            x.judged(&second, &l2).await.0,
            Some("ended_before"),
            "{why}"
        );
        x.end(&l2).await;
        x.back(&first).await;
        assert_eq!(
            x.judged(&x.bot, &first).await.0,
            Some("ended_before"),
            "{why}"
        );
        x.end(&first).await;
        let kept: bool = sqlx::query_scalar(
            "select bool_and(revoked_at is not null) from mandate_line where mandate_id = $1::uuid",
        )
        .bind(&old)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        assert!(kept, "{why}");
    }
}

/// 주인이 자기 세션으로 지금 쓴 글로 자기 에이전트를 깨웠을 때만, 그의 스레드에만 선다.
#[tokio::test]
async fn only_the_owners_own_post_starts_one() {
    use harkroom_server::core::mandate_stamp::stamp_reply;
    let Some(x) = world().await else { return };
    x.run("update agent_config set user_decide = false", &[])
        .await;
    let theirs = agent(&x.pool, "aw-theirs", &x.b.0).await;
    let none = async |head: &str, what: &str| {
        assert!(x.live(head).await.is_empty(), "{what}");
    };
    // 살아 있는 다른 스레드의 위임장이 적힌 머리.
    let (_, old, head) = x.opened_by_bot().await;
    let keeps = async |what: &str| {
        none(&head, what).await;
        assert_eq!(x.key(&head).await, Some(old.clone()), "{what}");
    };

    // 예약 글 — 깨우기는 한다.
    x.run(
        "insert into scheduled_message(channel_id, author_id, body, send_at, thread_root_id) \
         values ($1::uuid, $2::uuid, '@aw-bot later', now() - interval '1 minute', $3::uuid)",
        &[&x.ch, &x.a.0.id, &head],
    )
    .await;
    assert_eq!(
        harkroom_server::loops::scheduled::sweep(&x.pool, &x.st)
            .await
            .unwrap(),
        1
    );
    let sent = x.woken_by(&x.bot, "scheduled_post").await;
    assert_eq!(x.key(&sent).await, None);
    keeps("scheduled").await;

    // 계획판 「시작」.
    let doc = json!({ "goal": "g", "groups": [], "managerId": x.bot.id, "steps": [
        { "id": "s1", "title": "one", "state": "pending", "dependsOn": [], "assigneeId": x.bot.id, "links": [] } ] });
    x.run(
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
        &[&head, &x.ch, &doc.to_string()],
    )
    .await;
    let plan = harkroom_server::core::thread_plan_manager::routes(
        harkroom_server::core::thread_plan_manager::ManagerState {
            write: x.pool.clone(),
            post: Some(x.st.clone()),
        },
        harkroom_server::auth::AuthPools {
            read: x.pool.clone(),
            write: Some(x.pool.clone()),
        },
        std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let base = format!("http://{}", common::serve(plan.router).await);
    let rev: i64 = x.count("select rev::int8 from thread_plan").await;
    let (s, _, b) = common::send(
        &base,
        axum::http::Method::POST,
        &format!("/threads/{head}/plan/start"),
        &[
            ("authorization", x.a.1.as_str()),
            ("content-type", "application/json"),
        ],
        &json!({ "steps": [{ "id": "s1" }], "ifRev": rev }).to_string(),
    )
    .await;
    assert_eq!(s.as_u16(), 200, "{b}");
    let sent = x.woken_by(&x.bot, "plan_start").await;
    assert_eq!(x.key(&sent).await, None);
    keeps("plan start").await;

    // 에이전트의 글, 다른 사람의 답글, 남의 에이전트만 부른 답글.
    let l = x.lease(&sent).await;
    x.call(&x.bot, Some(&sent), &x.ch, &head, "aw-second", "none")
        .await;
    x.end(&l).await;
    keeps("agent").await;
    x.say(&x.b, Some(&head), "@aw-bot go").await;
    keeps("someone else").await;
    let quiet = x.head_by(&theirs, &head).await;
    x.set_key(&quiet, None).await;
    x.say(&x.a, Some(&quiet), "nice").await;
    x.say(&x.a, Some(&quiet), "@aw-theirs go").await;
    none(&quiet, "another's agent").await;
    // 남이 연 스레드.
    x.say(&x.a, Some(&quiet), "@aw-bot go").await;
    none(&quiet, "another's thread").await;
    // 자기 에이전트를 깨우지 않은 답글.
    let own = x.say(&x.a, None, "note").await;
    x.say(&x.a, Some(&own), "more").await;
    none(&own, "nobody woken").await;

    // 자동화 머리와 지워진 머리.
    for (what, spoil) in [
        (
            "automation head",
            "update message set meta = '{\"automation\": {}}' where id = $1::uuid",
        ),
        (
            "deleted head",
            "update message set deleted_at = now() where id = $1::uuid",
        ),
    ] {
        let h = x.say(&x.a, None, "note").await;
        x.say(&x.b, Some(&h), "keeps the thread").await;
        x.run(spoil, &[&h]).await;
        let m = x.say(&x.a, Some(&h), "@aw-bot go").await;
        assert_eq!(x.key(&m).await, None, "{what}");
        none(&h, what).await;
    }

    // 같은 글이라도 세션이 아니거나, 글쓴이가 다르거나, 그림 누름·자동화 글이거나, 깨움이 취소됐으면 세우지 않는다.
    let h = x.say(&x.a, None, "note").await;
    let m = x.say(&x.a, Some(&h), "@aw-bot go").await;
    let again = async |author: &str, session: bool| {
        x.run(
            "delete from mandate where root_message_id = $1::uuid",
            &[&h],
        )
        .await;
        let mut tx = x.pool.begin().await.unwrap();
        let made = stamp_reply(&mut tx, &m, author, &x.ch, &h, session)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(made.is_some(), x.live(&h).await.len() == 1);
        made.is_some()
    };
    assert!(again(&x.a.0.id, true).await);
    assert!(!again(&x.a.0.id, false).await, "no session");
    assert!(!again(&x.b.0.id, true).await, "not the author");
    for key in ["uiAction", "uiCheck", "automation"] {
        x.run(
            "update message set meta = jsonb_build_object($2, '{}'::jsonb) where id = $1::uuid",
            &[&m, key],
        )
        .await;
        assert!(!again(&x.a.0.id, true).await, "{key}");
    }
    x.run("update message set meta = '{}' where id = $1::uuid", &[&m])
        .await;
    x.run(
        "update wake set state = 'canceled' where message_id = $1::uuid",
        &[&m],
    )
    .await;
    assert!(!again(&x.a.0.id, true).await, "canceled wake");
}

/// 부르지 않아도 깬 자기 에이전트의 일에는 위임장이 선다 — 에이전트가 연 스레드의 답글과 DM. 남의 에이전트를 부르지 않고 깨운 것은 아니다.
#[tokio::test]
async fn waking_without_a_mention_starts_one_for_the_owner() {
    let Some(x) = world().await else { return };
    let (_, old, head) = x.opened_by_bot().await;
    let m = x.say(&x.a, Some(&head), "please go on").await;
    assert!(x.work(&m, &x.bot.id).await.is_some());
    let live = x.live(&head).await;
    assert_eq!(live.len(), 1);
    assert_ne!(live[0].0, old);
    assert_eq!(x.key(&m).await, Some(live[0].0.clone()));

    let dm = x.dm(&x.a.0, &x.bot).await;
    let top = x.say_in(&x.a, &dm, None, "please").await;
    assert_eq!(x.live(&top).await.len(), 1);
    let quiet = x.say_in(&x.a, &dm, None, "another").await;
    x.run(
        "delete from mandate where root_message_id = $1::uuid",
        &[&quiet],
    )
    .await;
    x.say_in(&x.a, &dm, Some(&quiet), "go on").await;
    assert_eq!(x.live(&quiet).await.len(), 1);

    // B 는 A 의 에이전트를 부르면 맡긴 사람으로 서지만, 부르지 않은 DM 으로는 서지 않는다.
    let dm = x.dm(&x.b.0, &x.bot).await;
    let top = x.say_in(&x.b, &dm, None, "please").await;
    assert!(x.work(&top, &x.bot.id).await.is_some());
    assert!(x.live(&top).await.is_empty());
    x.say_in(&x.b, &dm, Some(&top), "go on").await;
    assert!(x.live(&top).await.is_empty());
}

/// 다른 사람의 살아 있는 위임장은 넘겨받지 않고 머리 키도 그대로 둔다 — 이 스레드의 것이면 세우지 않고, 다른 스레드의 것이면 키만 둔다.
#[tokio::test]
async fn anothers_live_mandate_is_left_alone() {
    let Some(x) = world().await else { return };
    let theirs = async |head: &str| -> String {
        sqlx::query_scalar(
            "insert into mandate (owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
             values ($1::uuid, $1::uuid, $2::uuid, $3::uuid, $2::uuid) returning id::text",
        )
        .bind(&x.b.0.id)
        .bind(head)
        .bind(&x.ch)
        .fetch_one(&x.pool)
        .await
        .unwrap()
    };
    let head = x.say(&x.a, None, "note").await;
    let other = theirs(&head).await;
    for key in [None, Some(other.as_str())] {
        x.set_key(&head, key).await;
        let at = x.active_at(&other).await;
        let m = x.say(&x.a, Some(&head), "@aw-bot go").await;
        assert_eq!(x.key(&m).await, None);
        assert_eq!(x.key(&head).await.as_deref(), key);
        assert_eq!(x.live(&head).await, [(other.clone(), x.b.0.id.clone())]);
        assert_eq!(x.active_at(&other).await, at);
    }

    let far = x.say(&x.b, None, "theirs").await;
    let other = theirs(&far).await;
    let head = x.say(&x.a, None, "note").await;
    x.set_key(&head, Some(&other)).await;
    let (m, _, l) = x.started(&x.a, Some(&head)).await;
    let live = x.live(&head).await;
    assert_eq!(live.len(), 1);
    assert_eq!(x.key(&m).await, Some(live[0].0.clone()));
    assert_eq!(x.key(&head).await, Some(other));
    x.open_line(&head, "{}", "button").await;
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
}

/// 멈춘 일은 그 스레드에 새 위임장이 서도 닫힌 채다.
#[tokio::test]
async fn a_new_mandate_does_not_revive_a_stopped_work() {
    let Some(x) = world().await else { return };
    let (_, old, head) = x.opened_by_bot().await;
    let (_, w, l) = x.started(&x.a, Some(&head)).await;
    x.run(
        "delete from mandate where root_message_id = $1::uuid",
        &[&head],
    )
    .await;
    x.set_key(&head, Some(&old)).await;
    x.run(
        "update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid",
        &[&w, &x.a.0.id],
    )
    .await;
    x.end(&l).await;
    let (_, _, l2) = x.started(&x.a, Some(&head)).await;
    x.open_line(&head, "{}", "button").await;
    assert_eq!(x.judged(&x.bot, &l2).await.0, None);
    x.end(&l2).await;
    x.back(&l).await;
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("canceled"));
}

/// [이 일의 스레드에 더하기]는 머리에 다른 스레드의 위임장이 적혀 있어도 이 스레드의 위임장을 세워 더한다 — 버튼과 누름이 같다.
#[tokio::test]
async fn adding_works_where_the_head_names_another_thread() {
    let Some(x) = world().await else { return };
    x.switch_on().await;
    let (_, old, head) = x.opened_by_bot().await;
    let (m, _, l) = x.started(&x.a, Some(&head)).await;
    x.run(
        "delete from mandate where root_message_id = $1::uuid",
        &[&head],
    )
    .await;
    x.set_key(&head, Some(&old)).await;
    let at = x.active_at(&old).await;
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("no_mandate"));
    let (card, req) = x.refused_card(&x.bot, &x.ch, &head, &m, &l).await;
    assert_eq!(options(&x.meta(&card).await), ["approve_work", "deny"]);
    let v = x.seen_by(&x.bot, &req, &x.a.0.id).await;
    assert_eq!((&v["canAdd"], &v["why"]), (&json!(true), &Value::Null));
    assert_eq!(
        x.press(&x.bot, &req, &x.a.0.id, "approve_work").await,
        "granted"
    );
    let live = x.live(&head).await;
    assert_eq!(live.len(), 1);
    assert_eq!(x.key(&head).await, Some(live[0].0.clone()));
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
    assert_eq!(x.active_at(&old).await, at);
    // 앞 스레드의 위임장에는 줄이 생기지 않는다.
    let lines: i64 =
        sqlx::query_scalar("select count(*) from mandate_line where mandate_id = $1::uuid")
            .bind(&old)
            .fetch_one(&x.pool)
            .await
            .unwrap();
    assert_eq!(lines, 0);
}

/// 같은 스레드에 답글 둘, 또는 답글과 카드 승인이 한꺼번에 와도 모두 되고 위임장은 하나다.
#[tokio::test]
async fn replies_and_approvals_at_once_share_one_mandate() {
    let Some(x) = world().await else { return };
    x.switch_on().await;
    for round in 0..12 {
        let (_, old, head) = x.opened_by_bot().await;
        let (m, _, l) = x.started(&x.a, Some(&head)).await;
        let (_, req) = x.refused_card(&x.bot, &x.ch, &head, &m, &l).await;
        x.run(
            "delete from mandate where root_message_id = $1::uuid",
            &[&head],
        )
        .await;
        x.set_key(&head, Some(&old)).await;
        x.end(&l).await;
        let reply = || x.say(&x.a, Some(&head), "@aw-bot go");
        let press = async |wait: u64| {
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            x.press(&x.bot, &req, &x.a.0.id, "approve_work").await
        };
        let mut said = vec![];
        let mut pressed = None;
        match round % 3 {
            0 => said.extend(<[String; 2]>::from(tokio::join!(reply(), reply()))),
            1 => {
                let (a, p) = tokio::join!(reply(), press(round));
                said.push(a);
                pressed = Some(p);
            }
            _ => {
                let (a, b, p) = tokio::join!(reply(), reply(), press(round));
                said.extend([a, b]);
                pressed = Some(p);
            }
        }
        if let Some(p) = pressed {
            assert_eq!(p, "granted", "{round}");
        }
        let live = x.live(&head).await;
        assert_eq!(live.len(), 1, "{round}");
        for id in said.iter().chain([&head]) {
            assert_eq!(x.key(id).await, Some(live[0].0.clone()), "{round}");
        }
    }
}

/// 답글이 머리를 잠그려는 순간을 겹쳐 놓고 본다 — 두 트랜잭션이 저마다 머리의 공유 잠금을 쥔 채 위임장을 세우고, 카드 승인은 그 머리를 기다린다.
#[tokio::test]
async fn overlapping_transactions_do_not_wait_for_each_other() {
    use harkroom_server::core::mandate_card_thread::mandate_for_card_thread;
    use harkroom_server::core::mandate_stamp::stamp_reply;
    let Some(x) = world().await else { return };
    for card in [false, true] {
        let head = x.say(&x.a, None, "note").await;
        let mut replies = vec![];
        for _ in 0..2 {
            replies.push(x.say(&x.a, Some(&head), "@aw-bot go").await);
        }
        x.run(
            "delete from mandate where root_message_id = $1::uuid",
            &[&head],
        )
        .await;
        let mut txs = vec![];
        for _ in 0..2 {
            let mut tx = x.pool.begin().await.unwrap();
            // 답글을 넣을 때 외래키가 머리에 잡는 잠금 — 실제 길은 채널 잠금이 답글을 줄 세우므로 여기서는 그 잠금만 겹친다.
            sqlx::query("select 1 from message where id = $1::uuid for key share")
                .bind(&head)
                .execute(&mut *tx)
                .await
                .unwrap();
            txs.push(tx);
        }
        let approve = async {
            if !card {
                return None;
            }
            let mut tx = x.pool.begin().await.unwrap();
            let made = mandate_for_card_thread(
                &mut tx,
                &x.a.0.id,
                &x.a.0.id,
                &x.ch,
                &head,
                "2026-12-28T00:00:00Z",
            )
            .await
            .unwrap();
            tx.commit().await.unwrap();
            Some(made.expect("mandate").mandate_id)
        };
        let mut t2 = txs.pop().unwrap();
        let mut t1 = txs.pop().unwrap();
        let stamp = async |tx: &mut sqlx::Transaction<'static, sqlx::Postgres>, m: &str| {
            // 카드 승인이 먼저 머리를 기다리게 한다.
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
            stamp_reply(tx, m, &x.a.0.id, &x.ch, &head, true)
                .await
                .unwrap()
        };
        let (made, a, b) = tokio::join!(
            approve,
            async {
                let c = stamp(&mut t1, &replies[0]).await;
                t1.commit().await.unwrap();
                c
            },
            async {
                let c = stamp(&mut t2, &replies[1]).await;
                t2.commit().await.unwrap();
                c
            },
        );
        assert_eq!([&a, &b].iter().filter(|c| c.is_some()).count(), 1, "{card}");
        let live = x.live(&head).await;
        assert_eq!(live.len(), 1, "{card}");
        for m in &replies {
            assert_eq!(x.key(m).await, Some(live[0].0.clone()), "{card}");
        }
        assert_eq!(made, card.then(|| live[0].0.clone()));
    }
}

/// 켜기 전에 선 카드에는 표지가 없다 — 켠 뒤에는 오래 가는 승인이 모두 막히고 아무것도 쓰지 않는다.
#[tokio::test]
async fn an_older_card_takes_no_standing_approval_once_on() {
    let Some(x) = world().await else { return };
    let (head, _, l) = x.started(&x.a, None).await;
    let (card, req) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
    // 켬은 프로세스에 하나라, 켠 시험 뒤에 돌면 카드가 표지를 달고 선다 — 표지를 걷어 옛 카드로 만든다.
    x.run(
        "update message set meta = meta #- '{permissionRequest,work}' where id = $1::uuid",
        &[&card],
    )
    .await;
    x.switch_on().await;
    for old in ["approve", "approve_mandate", "approve_new_mandate"] {
        assert_eq!(
            x.press(&x.bot, &req, &x.a.0.id, old).await,
            "old_card",
            "{old}"
        );
    }
    let written =
        "select (select count(*) from mandate_line) + (select count(*) from account_grant)";
    assert_eq!(x.count(written).await, 0);
    let pending = "select count(*) from permission_request where status = 'pending'";
    assert_eq!(x.count(pending).await, 1);
    // [이번 한 번]은 이 판정에 걸리지 않는다(값을 싣지 않았으니 그다음 대조에서 멈춘다).
    assert_ne!(
        x.press(&x.bot, &req, &x.a.0.id, "approve_once").await,
        "old_card"
    );
}

/// 출처가 안 적힌 깨움이 섞인 턴은 머지 판정이 닫는다 — 그 턴의 카드도 더하기를 권하지 않는다.
#[tokio::test]
async fn a_turn_of_unknown_origin_is_offered_nothing_to_add() {
    let Some(x) = world().await else { return };
    x.switch_on().await;
    let (head, _, l) = x.started(&x.a, None).await;
    assert_eq!(
        card_work::offer(&x.bot.id, Some(&head)).await,
        card_work::Offer::Add
    );
    x.run(
        "insert into wake(account_id, message_id, channel_id, reason, origin) \
         select account_id, message_id, channel_id, reason, 'unrecorded' from wake where message_id = $1::uuid",
        &[&head],
    )
    .await;
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("unrecorded"));
    assert_eq!(
        card_work::offer(&x.bot.id, Some(&head)).await,
        card_work::Offer::Closed
    );
    let (card, _) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
    assert_eq!(options(&x.meta(&card).await), ["deny"]);
}

impl World {
    /// `bearer` 로 요청 `request` 의 허락을 뺀다 — (상태, 본문).
    async fn unadd(&self, base: &str, bearer: &str, request: &str) -> (u16, String) {
        let (s, _, b) = common::send(
            base,
            axum::http::Method::DELETE,
            &format!("/permission-requests/{request}/line"),
            &[("authorization", bearer)],
            "",
        )
        .await;
        (s.as_u16(), b)
    }

    async fn revoke_base(&self) -> String {
        let r = harkroom_server::core::work_line_revoke::routes(
            self.pool.clone(),
            harkroom_server::auth::AuthPools {
                read: self.pool.clone(),
                write: Some(self.pool.clone()),
            },
            std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        format!("http://{}", common::serve(r.router).await)
    }
}

/// 더한 허락은 주인만 뺀다. 그 밖의 거절은 모두 같은 답이고, 다른 줄은 그대로다. 빼면 다음 머지 판정이 막는다.
#[tokio::test]
async fn only_the_owner_takes_back_what_the_card_added() {
    use harkroom_server::core::work_line_revoke::offered;
    let Some(x) = world().await else { return };
    x.switch_on().await;
    // 주인(A)이 아닌 B 가 시킨 일 — 더하는 사람과 주인이 다르다.
    let (head, _, l) = x.started(&x.b, None).await;
    let (card, req) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
    assert_eq!(
        x.press(&x.bot, &req, &x.b.0.id, "approve_work").await,
        "granted"
    );
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
    // 주인 아닌 사람이 더한 줄은 청한 에이전트만 쓰고, 카드도 그렇게 적는다.
    let agents: Vec<String> = sqlx::query_scalar("select agent_ids::text[] from mandate_line")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert_eq!(agents, [x.bot.id.as_str()]);
    assert_eq!(
        x.meta(&card).await["permissionRequest"]["work"],
        json!({ "everyone": false })
    );
    // 같은 요청 id 를 적은 [이번 한 번] 꼴의 줄과, 같은 위임장의 다른 줄.
    for (limits, own) in [(r#"{"uses":1}"#, true), ("{}", false)] {
        sqlx::query(
            "insert into mandate_line(mandate_id, cap, scope, limits, agent_ids, granted_by, via, request_id) \
             select mandate_id, cap, 'repo:o/other', $1::jsonb, agent_ids, granted_by, via, case when $2 then request_id end \
               from mandate_line where request_id = $3::uuid and not (limits ? 'uses')",
        )
        .bind(limits)
        .bind(own)
        .bind(&req)
        .execute(&x.pool)
        .await
        .unwrap();
    }

    // 길이 붙기 전에는 카드가 빼기를 권하지 않는다.
    assert!(!offered(&x.bot.id, &req, &x.a.0.id).await.unwrap());
    let base = x.revoke_base().await;
    assert!(offered(&x.bot.id, &req, &x.a.0.id).await.unwrap());
    assert!(!offered(&x.bot.id, &req, &x.b.0.id).await.unwrap());
    // 뿌리를 못 보는 주인의 답은 숨김 답과 이 칸만 다르다(머지 판정이 다시 꺼진 때의 답과 같다).
    let mut want = card_work::hidden();
    let got = card_work::with_revoke(want.clone(), &x.bot.id, &req, &x.a.0.id)
        .await
        .unwrap();
    want["canRevoke"] = json!(true);
    assert_eq!(got, want);

    // PAT 는 에이전트 것만 인증된다.
    let pat = "aw-bot-pat";
    sqlx::query("insert into pat(account_id, label, token_hash) values ($1::uuid, 'x', $2)")
        .bind(&x.bot.id)
        .bind(harkroom_server::auth::hash_token(pat))
        .execute(&x.pool)
        .await
        .unwrap();
    let none = "00000000-0000-4000-8000-000000000000";
    let refusals = [
        x.unadd(&base, &x.b.1, &req).await,
        x.unadd(&base, &format!("Bearer {pat}"), &req).await,
        x.unadd(&base, &x.a.1, none).await,
        x.unadd(&base, &x.a.1, "nope").await,
    ];
    assert_eq!(refusals[0].0, 404, "{refusals:?}");
    assert!(refusals.iter().all(|r| *r == refusals[0]), "{refusals:?}");
    let live = "select count(*) from mandate_line where revoked_at is null";
    assert_eq!(x.count(live).await, 3);

    // 카드에 적지 못하면 줄도 그대로 남는다.
    for sql in [
        "create function aw_boom() returns trigger language plpgsql as $$ begin raise exception 'boom'; end $$",
        "create trigger aw_boom before update on message for each row execute function aw_boom()",
    ] {
        sqlx::query(sql).execute(&x.pool).await.unwrap();
    }
    assert_eq!(x.unadd(&base, &x.a.1, &req).await.0, 500);
    assert_eq!(x.count(live).await, 3);
    let audits = "select count(*) from audit_log where action = 'mandate.line.revoked'";
    assert_eq!(x.count(audits).await, 0);
    sqlx::query("drop trigger aw_boom on message")
        .execute(&x.pool)
        .await
        .unwrap();

    let (s, b) = x.unadd(&base, &x.a.1, &req).await;
    assert_eq!(s, 200, "{b}");
    let mandate: String = sqlx::query_scalar("select id::text from mandate")
        .fetch_one(&x.pool)
        .await
        .unwrap();
    assert!(!b.contains(&mandate), "{b}");
    let meta = x.meta(&card).await;
    assert!(meta["permissionRequest"]["lineRevokedAt"].is_string());
    assert!(!meta.to_string().contains(&mandate));
    assert_eq!(x.count(live).await, 2);
    assert_eq!(x.count(audits).await, 1);
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("no_line"));
    assert!(!offered(&x.bot.id, &req, &x.a.0.id).await.unwrap());
    // 이미 뺐다는 말은 주인에게만 한다.
    assert_eq!(x.unadd(&base, &x.a.1, &req).await.0, 409);
    assert_eq!(x.unadd(&base, &x.b.1, &req).await, refusals[0]);
}

/// 사람 → bot(스레드 머리) → 가운데 담당 → 아래 담당, 그 아래 담당의 보고가 bot 을 깨운다.
struct Below {
    /// bot 의 뿌리 일.
    root: String,
    /// bot 이 쓴 스레드 머리.
    head: String,
    /// bot 이 가운데 담당에게 넘긴 글.
    given: String,
    /// 가운데 담당이 넘긴 글.
    passed: String,
    /// 아래 담당의 일.
    leaf: String,
}

impl World {
    /// `cause` 로 도는 `who` 의 턴이 쓴 새 글(스레드 머리).
    async fn head_by(&self, who: &Account, cause: &str) -> String {
        let args = json!({ "channelId": self.ch, "body": "bundle" });
        let out = answer_message(&self.st, who, &args, Some(cause), None, true)
            .await
            .expect("head not posted");
        sqlx::query_scalar(
            "select id::text from message where author_id = $1::uuid and thread_root_id is null order by seq desc limit 1",
        )
        .bind(&who.id)
        .fetch_one(&self.pool)
        .await
        .unwrap_or_else(|e| panic!("{e}: {out}"))
    }

    async fn below(&self, mid: &Account, leaf: &Account) -> Below {
        let (task, root, l) = self.started(&self.a, None).await;
        let head = self.head_by(&self.bot, &task).await;
        let given = self
            .call(
                &self.bot,
                Some(&task),
                &self.ch,
                &head,
                &mid.handle,
                "report",
            )
            .await;
        self.end(&l).await;
        let l = self.lease_of(mid, &given).await;
        let passed = self
            .call(mid, Some(&given), &self.ch, &head, &leaf.handle, "report")
            .await;
        self.end(&l).await;
        let leaf = self
            .stamped(&passed, leaf, "team_delegated")
            .await
            .expect("piece");
        Below {
            root,
            head,
            given,
            passed,
            leaf,
        }
    }

    /// `cause` 로 도는 `who` 의 턴이 스레드 `root` 에 보고한다.
    async fn reports(&self, who: &Account, cause: &str, root: &str) -> String {
        let l = self.lease_of(who, cause).await;
        let r = self.report(who, cause, &self.ch, root).await;
        self.end(&l).await;
        r
    }

    async fn settled(&self, delegation: &str, who: &Account, outcome: &'static str) {
        self.run(
            "update team_delegation_item set outcome = $3, closed_at = now() \
              where delegation_id = $1::uuid and delegate_account_id = $2::uuid",
            &[delegation, &who.id, outcome],
        )
        .await;
    }

    /// `cause` 로 돌던 `who` 의 턴이 아직 도는 것으로 되돌린다 — 임대는 글 하나에 한 번만 나온다.
    async fn resumed(&self, who: &Account, cause: &str) -> String {
        sqlx::query_scalar(
            "update secret_turn_lease set ended_at = null where agent_id = $1::uuid and cause_message_id = $2::uuid returning id::text",
        )
        .bind(&who.id)
        .bind(cause)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 담당 `who` 가 자기 글로 끝낸 위임. `closed` 는 보고한 뒤 맡긴 쪽이 닫은 꼴이다.
    async fn ended_by_post(&self, delegation: &str, who: &Account, outcome: &str) {
        self.run(
            "with p as (insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
               select d.channel_id, d.thread_root_id, $2::uuid, 'done', 'user', '{}' from team_delegation d where d.id = $1::uuid \
               returning id) \
             update team_delegation_item set outcome = $3, closed_at = now(), closed_by_message_id = (select p.id from p), \
                    closed_reason = case when $3 = 'closed' then 'delegator_close' end \
              where delegation_id = $1::uuid and delegate_account_id = $2::uuid",
            &[delegation, &who.id, outcome],
        )
        .await;
    }

    /// 글 `msg` 로 깬 bot 의 턴 — (직접 머지를 닫은 까닭, 그 턴이 건 감시로 깬 머지를 닫은 까닭, 그 턴이 부른 쪽에 넘긴 일).
    async fn head_turn(
        &self,
        msg: &str,
        head: &str,
        pr: i64,
        to: &Account,
    ) -> (Option<&'static str>, Option<&'static str>, Option<String>) {
        let l = self.lease(msg).await;
        let direct = self.judged(&self.bot, &l).await.0;
        let w = self.watch(&self.bot, pr, head, Some(&l)).await;
        let hi = self
            .call(&self.bot, Some(msg), &self.ch, head, &to.handle, "none")
            .await;
        self.end(&l).await;
        self.merged(&self.bot, &w).await;
        let line = self.woken_by(&self.bot, "pr_watch").await;
        let l = self.lease(&line).await;
        let watched = self.judged(&self.bot, &l).await.0;
        self.end(&l).await;
        (direct, watched, self.stamped(&hi, to, "mention").await)
    }
}

/// 두 단계 아래 담당의 보고로 깬 스레드 머리 주인은 자기 일로 돌아간다 — 직접 머지도, 그 턴이 건 감시로 깬 머지도, 거기서 부른 일도.
#[tokio::test]
async fn a_report_from_further_down_returns_the_head_owner_to_its_own_work() {
    let Some(x) = world().await else { return };
    x.grant(&x.bot).await;
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    for (pr, how) in [(301, "open"), (302, "reported")] {
        let b = x.below(&second, &third).await;
        if how == "reported" {
            let d = x.delegation_of(&b.given).await;
            x.ended_by_post(&d, &second, "reported").await;
        }
        let r = x.reports(&third, &b.passed, &b.head).await;
        let own = Some(b.root.clone());
        let mid = x.stamped(&b.given, &second, "team_delegated").await;
        assert!(mid.is_some());
        // 부른 담당의 몫이 열려 있으면 그 담당의 일로, 이미 보고됐으면 부른 턴의 일 그대로.
        let told = if how == "open" { &mid } else { &own };
        assert_eq!(
            x.head_turn(&r, &b.head, pr, &second).await,
            (None, None, told.clone()),
            "{how}"
        );
        // 바로 위 담당은 위임의 결말로 제 일에 돌아간다 — 이 길은 그대로다.
        assert_eq!(
            x.stamped(&b.passed, &second, "delegation_done").await,
            mid,
            "{how}"
        );
        assert_eq!(x.stamped(&r, &x.bot, "thread_reply").await, own, "{how}");
    }
}

/// 하나로 정해지지 않거나 사이가 끊겼으면 돌아가지 않는다 — 머지는 닫히고, 그 턴의 감시와 부름은 일이 빈다.
#[tokio::test]
async fn a_broken_or_unclear_way_up_does_not_return_the_head_owner() {
    let Some(x) = world().await else { return };
    x.grant(&x.bot).await;
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    for (n, how) in [
        "middle failed",
        "middle timeout",
        "middle closed",
        "middle stopped",
        "middle work canceled",
        "root stopped",
        "writer stopped",
        "writer turn stopped",
        "another thread",
        "not in the chain",
        "twice above",
        "twice above, once past a failed piece",
    ]
    .into_iter()
    .enumerate()
    {
        let mut b = x.below(&second, &third).await;
        let d = x.delegation_of(&b.given).await;
        let mut writer = &third;
        match how {
            "middle failed" => x.settled(&d, &second, "failed").await,
            "middle timeout" => x.settled(&d, &second, "timeout").await,
            "middle closed" => {
                x.run(CLOSE_ITEMS_SQL, &[&x.bot.id, &b.head, &d, &second.id])
                    .await;
            }
            "middle stopped" => {
                settle_canceled_turn(&x.pool, &b.head, &second.id, "").await;
            }
            "middle work canceled" => {
                x.run(
                    "update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' \
                      where delegation_id = $1::uuid",
                    &[&d, &x.a.0.id],
                )
                .await;
            }
            "root stopped" => x.mark_stopped(&b.root).await,
            "writer turn stopped" => x.mark_stopped(&b.leaf).await,
            "writer stopped" => {
                settle_canceled_turn(&x.pool, &b.head, &third.id, "").await;
            }
            "another thread" | "not in the chain" => {
                let (task, _, l) = x.started(&x.a, None).await;
                b.head = x.head_by(&x.bot, &task).await;
                x.end(&l).await;
                if how == "not in the chain" {
                    // 사람이 second 에게 바로 시킨 일 — bot 은 사슬에 없다.
                    let task = x.say(&x.a, None, "@aw-second go").await;
                    let l = x.lease_of(&second, &task).await;
                    b.passed = x
                        .call(&second, Some(&task), &x.ch, &b.head, "aw-third", "report")
                        .await;
                    x.end(&l).await;
                    b.leaf = x
                        .stamped(&b.passed, &third, "team_delegated")
                        .await
                        .unwrap();
                }
            }
            _ => {
                // 사람 → bot → third → bot → second: bot 의 일이 위에 둘이다.
                let l = x.lease_of(&third, &b.passed).await;
                let back = x
                    .call(&third, Some(&b.passed), &x.ch, &b.head, "aw-bot", "report")
                    .await;
                x.end(&l).await;
                let l = x.lease(&back).await;
                b.passed = x
                    .call(&x.bot, Some(&back), &x.ch, &b.head, "aw-second", "report")
                    .await;
                x.end(&l).await;
                b.leaf = x
                    .stamped(&b.passed, &second, "team_delegated")
                    .await
                    .unwrap();
                writer = &second;
                if how != "twice above" {
                    let d = x.delegation_of(&back).await;
                    x.settled(&d, &x.bot, "failed").await;
                }
            }
        }
        let r = x.reports(writer, &b.passed, &b.head).await;
        assert_eq!(
            x.stamped(&r, &x.bot, "thread_reply").await,
            Some(b.leaf),
            "{how}"
        );
        assert_eq!(
            x.head_turn(&r, &b.head, 310 + n as i64, writer).await,
            (Some("not_assignee"), Some("no_work"), None),
            "{how}"
        );
    }
}

/// 한 글이 답글과 위임 소식으로 함께 깨워도 두 일이 어긋나지 않는다. 담당의 몫이 실패로 끝난 뒤면 둘을 합쳐도 일이 서지 않는다.
#[tokio::test]
async fn a_reply_that_is_also_news_names_one_work() {
    let Some(x) = world().await else { return };
    x.grant(&x.bot).await;
    let second = x.agent_named("aw-second").await;
    for ended in ["reported", "failed"] {
        let (task, root, l) = x.started(&x.a, None).await;
        let head = x.head_by(&x.bot, &task).await;
        let m = x
            .call(&x.bot, Some(&task), &x.ch, &head, "aw-second", "report")
            .await;
        x.end(&l).await;
        let d = x.delegation_of(&m).await;
        if ended == "reported" {
            x.ended_by_post(&d, &second, ended).await;
        } else {
            x.settled(&d, &second, ended).await;
        }
        let r = x.reports(&second, &m, &head).await;
        // 소식 표시는 보고된 몫에만 붙는다. 실패한 몫은 이 글을 소식으로 직접 싣는다.
        x.run(
            "update team_delegation_item set update_pending_message_id = $2::uuid, \
                    update_pending_at = now() - interval '2 minutes' where delegation_id = $1::uuid",
            &[&d, &r],
        )
        .await;
        sweep(&x.pool, true).await.unwrap();
        let want = (ended == "reported").then_some(root);
        assert_eq!(x.stamped(&r, &x.bot, "delegation_update").await, want);
        let l = x.lease(&r).await;
        assert_eq!(x.turn(&r).await, want, "{ended}");
        assert_eq!(
            x.judged(&x.bot, &l).await.0,
            want.is_none().then_some("no_work"),
            "{ended}"
        );
        x.end(&l).await;
        if want.is_some() {
            assert_eq!(x.stamped(&r, &x.bot, "thread_reply").await, want);
        }
    }
}

/// 알리는 부름(`agent.call` 의 `expect: "none"`)이 불린 쪽 자신의 일을 잇는지(`wake_origin::told`) 보는 도우미.
impl World {
    /// `cause` 로 도는 `who` 의 턴이 `to` 를 알리는 부름으로 불렀을 때 그 깨움에 적힌 일.
    async fn tells(&self, who: &Account, cause: &str, root: &str, to: &Account) -> Option<String> {
        let l = self.lease_of(who, cause).await;
        let m = self
            .call(who, Some(cause), &self.ch, root, &to.handle, "none")
            .await;
        self.end(&l).await;
        self.stamped(&m, to, "mention").await
    }

    /// 임대 없이 부른다 — 이미 도는 턴의 부름.
    async fn tell(&self, who: &Account, cause: &str, root: &str, to: &Account) -> Option<String> {
        let m = self
            .call(who, Some(cause), &self.ch, root, &to.handle, "none")
            .await;
        self.stamped(&m, to, "mention").await
    }

    async fn piece(
        &self,
        step: Option<&str>,
        lead: &Account,
        to: &Account,
        root: &str,
    ) -> Option<(String, String)> {
        let mut c = self.pool.acquire().await.unwrap();
        wake_origin::open_piece(&mut c, &lead.id, &to.id, root, step).await
    }
}

/// 이미 일을 주고받는 두 에이전트 사이의 알리는 부름은 불린 쪽 자신의 일을 잇는다 — 두 방향 모두, 되부르는 왕복도. 그 턴은 머지 판정을 지나고 다시
/// 넘길 수 있다.
#[tokio::test]
async fn a_told_agent_returns_to_its_own_piece_both_ways() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    x.grant(&x.bot).await;
    x.grant(&second).await;
    let (head, root, l, m, child) = x.handed().await;
    // 맡긴 쪽 → 담당.
    let down = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "none")
        .await;
    x.end(&l).await;
    assert_eq!(
        x.stamped(&down, &second, "mention").await,
        Some(child.clone())
    );
    // 그 턴 → 맡긴 쪽 → 다시 담당.
    let l = x.lease_of(&second, &down).await;
    assert_eq!(x.judged(&second, &l).await.0, None);
    let up = x
        .call(&second, Some(&down), &x.ch, &head, "aw-bot", "none")
        .await;
    x.end(&l).await;
    assert_eq!(x.stamped(&up, &x.bot, "mention").await, Some(root.clone()));
    let l = x.lease(&up).await;
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
    assert_eq!(
        x.tell(&x.bot, &up, &head, &second).await,
        Some(child.clone())
    );
    // 이은 턴이 새로 맡긴 일도 제 일 아래에 선다.
    let next = x
        .call(&x.bot, Some(&up), &x.ch, &head, "aw-second", "report")
        .await;
    let next = x.stamped(&next, &second, "team_delegated").await.unwrap();
    assert_eq!(x.child(&next).await[0], Some(root));
    // 앞 위임은 같은 순간에 대체됐다 — 새 위임의 일을 잇는 데 걸리지 않는다.
    assert_eq!(x.closed_as(&m).await.as_deref(), Some("superseded"));
    assert_eq!(x.tell(&x.bot, &up, &head, &second).await, Some(next));
    x.end(&l).await;
}

/// 보고된 위임: 담당이 맡긴 쪽을 부르면 이어지고, 맡긴 쪽이 담당을 부르면 부른 턴의 일이 그대로다. `reply` 로 맡긴 것만 열려 있어도 같다.
#[tokio::test]
async fn only_an_open_report_piece_is_followed_down() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l, m, child) = x.handed().await;
    x.end(&l).await;
    let l = x.lease_of(&second, &m).await;
    x.report(&second, &m, &x.ch, &head).await;
    assert_eq!(
        x.tell(&second, &m, &head, &x.bot).await,
        Some(root.clone()),
        "reported, up"
    );
    x.end(&l).await;
    let (again, newer, l) = x.started(&x.a, Some(&head)).await;
    let got = x.tell(&x.bot, &again, &head, &second).await;
    x.end(&l).await;
    assert_eq!(got, Some(newer), "reported, down");
    assert_ne!(got, Some(child));

    let (head, root, l) = x.started(&x.a, None).await;
    x.call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "reply")
        .await;
    assert_eq!(
        x.tell(&x.bot, &head, &head, &second).await,
        Some(root),
        "reply only"
    );
    x.end(&l).await;
}

/// 한 글로 여럿을 부르면 에이전트마다 따로 정한다. 팀으로 펼친 팀원과 본문에 적은 이름, 진행 글은 자기 일로 잇지 않는다.
#[tokio::test]
async fn each_told_agent_is_decided_alone_and_only_by_name() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let (head, root, l, _, child) = x.handed().await;
    let call = |to: Value, body: &'static str| {
        let args = json!({ "channelId": x.ch, "threadRootId": head, "body": body, "to": to, "expect": "none" });
        let (x, head) = (&x, &head);
        async move {
            let out = answer_call(&x.st, &x.bot, &args, Some(head), None, true, true)
                .await
                .expect("call not posted");
            x.last_post(&x.bot, head, &out).await
        }
    };
    for to in [
        json!(["aw-second", "aw-third"]),
        json!(["aw-third", "@aw-second"]),
        json!([third.id, second.id]),
    ] {
        let m = call(to.clone(), "news").await;
        assert_eq!(
            x.stamped(&m, &second, "mention").await,
            Some(child.clone()),
            "{to}"
        );
        assert_eq!(
            x.stamped(&m, &third, "mention").await,
            Some(root.clone()),
            "{to}"
        );
    }
    // 본문 머리에 글자로 적은 이름 — `to` 에 없다.
    let m = call(json!(["aw-third"]), "@aw-second news").await;
    let woken: Vec<Option<String>> = sqlx::query_scalar(
        "select auth_work_id::text from wake where message_id = $1::uuid and account_id = $2::uuid",
    )
    .bind(&m)
    .bind(&second.id)
    .fetch_all(&x.pool)
    .await
    .unwrap();
    assert!(!woken.contains(&Some(child.clone())), "{woken:?}");
    // 팀으로 펼친 담당.
    let team: String = sqlx::query_scalar(
        "insert into agent_team(name, created_by) values ('aw-crew', $1::uuid) returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    x.run(
        "insert into agent_team_member(team_id, agent_account_id) values ($1::uuid, $2::uuid)",
        &[&team, &second.id],
    )
    .await;
    let m = call(json!(["aw-crew"]), "news").await;
    assert_eq!(x.stamped(&m, &second, "mention").await, Some(root.clone()));
    // 팀과 함께 이름으로도 적었으면 바로 가리킨 것이다.
    let m = call(json!(["aw-crew", "aw-second"]), "news").await;
    assert_eq!(x.stamped(&m, &second, "mention").await, Some(child));
    x.end(&l).await;
}

/// 부른 턴의 일이 비었거나, 다른 사람의 것이거나, 멈췄거나, 다른 소유자가 끼었으면 불린 쪽의 일로 잇지 않는다.
#[tokio::test]
async fn the_calling_turn_needs_a_live_work_of_the_same_people() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, l, given, child) = x.handed().await;
    x.end(&l).await;
    // 다른 사람이 부른 턴 — 그 사람의 일 그대로.
    let (by_b, theirs, l) = x.started(&x.b, Some(&head)).await;
    assert_eq!(x.tell(&x.bot, &by_b, &head, &second).await, Some(theirs));
    x.end(&l).await;
    // 다른 사람이 답한 카드로 깬 턴 — 빈 채다.
    let (asked, _, l) = x.started(&x.a, Some(&head)).await;
    let card = x.ask(&head, &asked).await;
    x.end(&l).await;
    x.answer(&card, &x.b.0.id).await;
    assert_eq!(x.tells(&x.bot, &card, &head, &second).await, None);
    // 같은 사람의 새 글은 잇는다.
    let (again, newer, l) = x.started(&x.a, Some(&head)).await;
    assert_eq!(
        x.tell(&x.bot, &again, &head, &second).await,
        Some(child.clone())
    );
    // 그 턴이 멈췄으면 아니다.
    x.mark_stopped(&newer).await;
    assert_eq!(x.tell(&x.bot, &again, &head, &second).await, Some(newer));
    x.end(&l).await;
    // 이을 일의 소유자가 다르거나 모른다.
    let below = x.lease_of(&second, &given).await;
    for owner in [Some(x.b.0.id.as_str()), None] {
        sqlx::query("update auth_work set assignee_owner_id = $2::uuid where id = $1::uuid")
            .bind(&child)
            .bind(owner)
            .execute(&x.pool)
            .await
            .unwrap();
        let (again, newer, l) = x.started(&x.a, Some(&head)).await;
        let got = x.tell(&x.bot, &again, &head, &second).await;
        x.end(&l).await;
        assert_eq!(got, Some(newer), "{owner:?}");
        // 위쪽으로도 같다.
        assert_eq!(
            x.tell(&second, &given, &head, &x.bot).await,
            Some(child.clone()),
            "{owner:?}"
        );
    }
    x.end(&below).await;
    // 이을 일이 멈췄다.
    x.run(
        "update auth_work set assignee_owner_id = $2::uuid where id = $1::uuid",
        &[&child, &x.a.0.id],
    )
    .await;
    let (again, newer, l) = x.started(&x.a, Some(&head)).await;
    assert_eq!(
        x.tell(&x.bot, &again, &head, &second).await,
        Some(child.clone())
    );
    x.mark_stopped(&child).await;
    assert_eq!(x.tell(&x.bot, &again, &head, &second).await, Some(newer));
    x.end(&l).await;
}

/// 다른 스레드에서 시킨 일로 부르더라도 그 스레드에서 맡긴 열린 위임이 있으면 담당의 일을 잇고, 두 일을 측정에 남긴다. 열린 위임끼리 처음 시킨
/// 스레드가 갈리거나 일이 적혀 있지 않은 것이 섞이면 잇지 않는다.
#[tokio::test]
async fn a_call_from_another_threads_work_follows_the_open_piece() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, l, m, child) = x.handed().await;
    x.end(&l).await;
    let (far, mine, lf) = x.started(&x.a, None).await;
    assert_eq!(
        x.tell(&x.bot, &far, &head, &second).await,
        Some(child.clone())
    );
    // 맡긴 스레드가 아닌 곳에서 부르면 관계를 보지 않는다.
    assert_eq!(
        x.tell(&x.bot, &far, &far, &second).await,
        Some(mine.clone())
    );

    let mut c = x.pool.acquire().await.unwrap();
    let from = wake_origin::Stamp::for_test(wake_origin::WakeOrigin::AgentCall, Some(&mine));
    let told = wake_origin::told(&mut c, &from, &x.bot.id, &[&second.id], &head).await;
    let e = wake_origin::told_event(&told[0], &x.ch, &head, &m);
    assert_eq!((told.len(), e.kind), (1, "auth_work.told"));
    assert_eq!(e.account_id.as_deref(), Some(second.id.as_str()));
    assert_eq!(e.ref_id.as_deref(), Some(m.as_str()));
    assert_eq!(
        e.detail,
        Some(json!({ "from": mine, "to": child, "way": "down" }))
    );
    drop(c);

    // 이 스레드에 다른 스레드의 일로 맡긴 위임이 하나 더 열려 있다 — 단계가 달라 대체되지 않은 꼴.
    let d = x.delegation_of(&m).await;
    let other = x
        .call(&x.bot, Some(&far), &x.ch, &head, "aw-second", "report")
        .await;
    x.run(
        "update team_delegation_item set outcome = null, closed_reason = null, closed_at = null where delegation_id = $1::uuid",
        &[&d],
    )
    .await;
    assert_eq!(
        x.tell(&x.bot, &far, &head, &second).await,
        Some(mine.clone())
    );
    let od = x.delegation_of(&other).await;
    let ow = x.stamped(&other, &second, "team_delegated").await.unwrap();
    for (id, step) in [(&d, "s1"), (&od, "s2")] {
        x.run(
            "update team_delegation set plan_step_id = $2::text where id = $1::uuid",
            &[id, step],
        )
        .await;
    }
    // 단계를 주면 그 단계의 것만 본다.
    let piece = |step| x.piece(step, &x.bot, &second, &head);
    assert_eq!(piece(None).await, None);
    assert_eq!(piece(Some("s1")).await, Some((child.clone(), d.clone())));
    assert_eq!(piece(Some("s2")).await, Some((ow, od.clone())));
    assert_eq!(piece(Some("s3")).await, None);
    // 일이 적혀 있지 않은 열린 위임.
    x.run(
        "delete from auth_work where delegation_id = $1::uuid",
        &[&od],
    )
    .await;
    assert_eq!(piece(None).await, None);
    assert_eq!(x.tell(&x.bot, &far, &head, &second).await, Some(mine));
    x.end(&lf).await;
}

/// 불린 쪽이 부른 턴의 일 위쪽에 있는데 조건에 걸렸으면, 반대 방향으로 맡긴 열린 위임이 있어도 그것으로 잇지 않는다.
#[tokio::test]
async fn a_blocked_way_up_is_not_replaced_by_the_way_down() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for blocked in [false, true] {
        let (head, root, l, m, child) = x.handed().await;
        x.end(&l).await;
        // 막힌 꼴 — 위쪽으로 잇는 것은 맡긴 스레드에서만이다.
        let side = x.say(&x.a, None, "another thread").await;
        let at = if blocked { &side } else { &head };
        // 담당이 맡긴 쪽에게 되맡긴 일도 그 스레드에 열려 있다.
        let l = x.lease_of(&second, &m).await;
        x.call(&second, Some(&m), &x.ch, at, "aw-bot", "report")
            .await;
        assert_eq!(x.canceled(&child).await, Some(false));
        assert!(x.piece(None, &second, &x.bot, at).await.is_some());
        let want = if blocked { child } else { root };
        assert_eq!(
            x.tell(&second, &m, at, &x.bot).await,
            Some(want),
            "{blocked}"
        );
        x.end(&l).await;
    }
}

/// 이을 위임보다 나중에 둘 사이에 맡긴 일이 멈췄으면 두 방향 모두 잇지 않는다 — 언제 멈췄는지는 상관없다. 담당의 글로 끝났거나 살아 있는 일로 대체된
/// 것은 멈춘 것이 아니고, 먼저 맡긴 일의 멈춤도 상관없다.
#[tokio::test]
async fn a_later_stopped_piece_blocks_the_earlier_one() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let cases: [(&str, &'static str, bool); 8] = [
        (
            "open",
            "select 1 where $1::uuid is not null and $2::uuid is not null",
            true,
        ),
        (
            "turn stopped",
            "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, canceled_via = 'turn_stop' \
              where delegation_id = $1::uuid and $2::uuid is not null",
            false,
        ),
        (
            "canceled",
            "update team_delegation_item set outcome = 'canceled', closed_at = now() where delegation_id = $1::uuid and $2::uuid is not null",
            false,
        ),
        (
            "timeout",
            "update team_delegation_item set outcome = 'timeout', closed_at = now() where delegation_id = $1::uuid and $2::uuid is not null",
            false,
        ),
        (
            "closed without a report",
            "update team_delegation_item set outcome = 'closed', closed_reason = 'delegator_close', closed_at = now() \
              where delegation_id = $1::uuid and $2::uuid is not null",
            false,
        ),
        (
            "closed after a report",
            "update team_delegation_item set outcome = 'closed', closed_reason = 'delegator_close', closed_at = now(), \
                    closed_by_message_id = $2::uuid where delegation_id = $1::uuid",
            true,
        ),
        (
            "without a record",
            "delete from auth_work where delegation_id = $1::uuid and $2::uuid is not null",
            false,
        ),
        (
            "superseded without an heir",
            "update team_delegation_item set outcome = 'closed', closed_reason = 'superseded', closed_at = now() \
              where delegation_id = $1::uuid and $2::uuid is not null",
            false,
        ),
    ];
    for (name, sql, want) in cases {
        let (head, root, l, m, child) = x.handed().await;
        // `reply` 로 나중에 맡긴 것 — 이을 후보는 아니지만 멈춤은 센다. 앞 위임은 단계가 달라 대체되지 않은 꼴로 되돌린다.
        let (later, _) = x.again(&head, "reply").await;
        x.run(
            "update team_delegation_item set outcome = null, closed_reason = null, closed_at = null where delegation_id = $1::uuid",
            &[&x.delegation_of(&m).await],
        )
        .await;
        x.run(sql, &[&x.delegation_of(&later).await, &later]).await;
        let got = x.tell(&x.bot, &head, &head, &second).await;
        x.end(&l).await;
        assert_eq!(
            got,
            Some(if want { child.clone() } else { root.clone() }),
            "{name}, down"
        );
        let got = x.tells(&second, &m, &head, &x.bot).await;
        assert_eq!(got, Some(if want { root } else { child }), "{name}, up");
    }

    // 먼저 맡긴 일이 멈춘 뒤 새로 맡겼으면 새 일을 잇는다.
    let (head, _, l, m, old) = x.handed().await;
    x.mark_stopped(&old).await;
    let (_, new) = x.again(&head, "report").await;
    assert_eq!(x.closed_as(&m).await.as_deref(), Some("superseded"));
    assert_eq!(x.tell(&x.bot, &head, &head, &second).await, Some(new));
    x.end(&l).await;
}

/// 나중에 맡긴 일이 살아 있는 새 위임으로 대체됐으면 멈춘 것이 아니고, 이어받은 일이 멈췄으면 멈춘 것이다.
#[tokio::test]
async fn a_later_replaced_piece_is_judged_by_its_heir() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for stopped in [false, true] {
        let (head, root, l, m, child) = x.handed().await;
        let (next, _) = x.again(&head, "reply").await;
        let (_, heir) = x.again(&head, "reply").await;
        assert_eq!(x.closed_as(&next).await.as_deref(), Some("superseded"));
        x.run(
            "update team_delegation_item set outcome = null, closed_reason = null, closed_at = null where delegation_id = $1::uuid",
            &[&x.delegation_of(&m).await],
        )
        .await;
        if stopped {
            x.mark_stopped(&heir).await;
        }
        assert_eq!(
            x.tell(&x.bot, &head, &head, &second).await,
            Some(if stopped { root } else { child }),
            "{stopped}"
        );
        x.end(&l).await;
    }
}

/// 담당의 알리는 부름이 위임 소식으로도 실려 한 글로 두 번 깨워도 일은 하나다.
#[tokio::test]
async fn a_told_lead_that_also_gets_news_has_one_work() {
    let Some(x) = world().await else { return };
    x.grant(&x.bot).await;
    let second = x.agent_named("aw-second").await;
    let (head, root, l, m, _) = x.handed().await;
    x.end(&l).await;
    let l = x.lease_of(&second, &m).await;
    x.report(&second, &m, &x.ch, &head).await;
    let hi = x
        .call(&second, Some(&m), &x.ch, &head, "aw-bot", "none")
        .await;
    x.end(&l).await;
    x.run(
        "update team_delegation_item set update_pending_message_id = $2::uuid, \
                update_pending_at = now() - interval '2 minutes' where delegation_id = $1::uuid",
        &[&x.delegation_of(&m).await, &hi],
    )
    .await;
    assert_eq!(x.stamped(&hi, &x.bot, "mention").await, Some(root.clone()));
    sweep(&x.pool, true).await.unwrap();
    let rows: i64 = sqlx::query_scalar(
        "select count(*) from wake where message_id = $1::uuid and account_id = $2::uuid",
    )
    .bind(&hi)
    .bind(&x.bot.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert!(rows >= 1);
    let l = x.lease(&hi).await;
    assert_eq!(x.turn(&hi).await, Some(root));
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
    x.end(&l).await;
}

/// 실패 글로 닫힌 위임 뒤의 도우미.
impl World {
    /// `cause` 로 돌던 `who` 의 턴이 실패 글로 의무를 닫고 끝난다 — 러너는 이 뒤에 같은 글로 다시 돌린다.
    async fn fails(&self, who: &Account, cause: &str, root: &str) -> String {
        let l = self.lease_of(who, cause).await;
        let args = json!({ "channelId": self.ch, "threadRootId": root, "body": "will retry", "retryable": true });
        let out = answer_fail(&self.st, who, &args, Some(cause), None, true)
            .await
            .expect("fail not posted");
        self.end(&l).await;
        self.last_post(who, root, &out).await
    }

    /// A 가 시킨 턴이 넘긴 일을 담당이 실패 글로 닫았다 — (머리, 뿌리 일, 도는 임대, 위임 글, 하위 일, 실패 글).
    async fn failed(&self) -> (String, String, String, String, String, String) {
        let second = self.agent_named("aw-second").await;
        let (head, root, l, m, child) = self.handed().await;
        let f = self.fails(&second, &m, &head).await;
        let how: (Option<String>, Option<String>) = sqlx::query_as(
            "select outcome, closed_by_message_id::text from team_delegation_item where delegation_id = $1::uuid",
        )
        .bind(self.delegation_of(&m).await)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        assert_eq!(how, (Some("failed".to_owned()), Some(f.clone())));
        (head, root, l, m, child, f)
    }

    /// 담당의 턴을 멈춘 감사 줄만 남긴다.
    async fn stop_line(&self, who: &Account, detail: Value, ago: &str) {
        self.run(
            "insert into audit_log (action, target, detail, at) \
             values ('agent.turn.canceled', $1, $2::jsonb, now() - $3::interval)",
            &[&who.id, &detail.to_string(), ago],
        )
        .await;
    }
}

/// 실패 글로 닫힌 위임의 담당을 글로만 다시 부르거나, 다시 돈 담당이 소식을 올려도 저마다 제 일로 돈다. 그 턴은 머지 판정을 지나고 다시 넘길 수 있다.
#[tokio::test]
async fn a_failed_piece_goes_on_in_its_own_work() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    x.grant(&x.bot).await;
    x.grant(&second).await;
    let (head, root, l, m, child, _) = x.failed().await;
    let again = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "none")
        .await;
    assert_eq!(
        x.stamped(&again, &second, "mention").await,
        Some(child.clone())
    );
    x.end(&l).await;
    let l = x.lease_of(&second, &again).await;
    assert_eq!(x.judged(&second, &l).await.0, None);
    let next = x
        .call(&second, Some(&again), &x.ch, &head, "aw-bot", "report")
        .await;
    let next = x.stamped(&next, &x.bot, "team_delegated").await.unwrap();
    assert_eq!(x.child(&next).await[0], Some(child));
    x.end(&l).await;

    // 다시 돈 턴의 보고 — 실제로 쓸어 깨우는 길.
    let (head, root2, l, m2, _, _) = x.failed().await;
    x.end(&l).await;
    x.resumed(&second, &m2).await;
    let news = x.report(&second, &m2, &x.ch, &head).await;
    x.run(
        "update team_delegation_item set update_pending_message_id = $2::uuid, \
                update_pending_at = now() - interval '2 minutes' where delegation_id = $1::uuid",
        &[&x.delegation_of(&m2).await, &news],
    )
    .await;
    sweep(&x.pool, true).await.unwrap();
    assert_eq!(
        x.stamped(&news, &x.bot, "delegation_update").await,
        Some(root2.clone())
    );
    let l = x.lease(&news).await;
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
    assert_ne!((root, m), (root2, m2));
}

/// 실패 뒤라도 멈췄거나 멈췄는지 모르면 잇지 않는다 — 부름에는 부른 턴의 일이 그대로 적히고, 소식은 빈다.
#[tokio::test]
async fn a_failed_piece_that_may_be_stopped_is_not_followed() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let item = |set: &str| {
        format!(
            "update team_delegation_item set {set} where delegation_id = $1::uuid and $2::uuid is not null and $3::uuid is not null"
        )
    };
    let stop = |target: &str| {
        format!(
            "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, canceled_via = 'turn_stop' \
              where {target} and $1::uuid is not null and $2::uuid is not null and $3::uuid is not null"
        )
    };
    let failure = |set: &str| {
        format!(
            "update message set {set} where id = $2::uuid and $1::uuid is not null and $3::uuid is not null"
        )
    };
    let cases: Vec<(&str, String, bool)> = vec![
        ("failed", item("outcome = outcome"), true),
        ("canceled", item("outcome = 'canceled'"), false),
        ("timeout", item("outcome = 'timeout'"), false),
        (
            "closed",
            item("outcome = 'closed', closed_reason = 'delegator_close'"),
            false,
        ),
        ("no post", item("closed_by_message_id = null"), false),
        (
            "another's post",
            item(
                "closed_by_message_id = (select d.thread_root_id from team_delegation d where d.id = delegation_id)",
            ),
            false,
        ),
        ("piece stopped", stop("delegation_id = $1::uuid"), false),
        ("root stopped", stop("id = $3::uuid"), false),
        (
            "told as stopped",
            failure("meta = jsonb_set(meta, '{failure,code}', '\"canceled\"')"),
            false,
        ),
        (
            "another code",
            failure("meta = jsonb_set(meta, '{failure,code}', '\"slow_start\"')"),
            true,
        ),
        ("post deleted", failure("deleted_at = now()"), false),
    ];
    let news_of = async |m: &str, head: &str| {
        x.resumed(&second, m).await;
        let news = x.report(&second, m, &x.ch, head).await;
        let mut c = x.pool.acquire().await.unwrap();
        let d = x.delegation_of(m).await;
        wake_origin::delegation_news(&mut c, &x.bot.id, &d, &second.id, &news)
            .await
            .work()
            .map(str::to_owned)
    };
    for (name, sql, want) in cases {
        let (head, root, l, m, child, f) = x.failed().await;
        let d = x.delegation_of(&m).await;
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(&d)
            .bind(&f)
            .bind(&root)
            .execute(&x.pool)
            .await
            .unwrap();
        let got = x.tell(&x.bot, &head, &head, &second).await;
        // 뿌리가 멈췄어도 부른 턴의 일은 적힌 채다 — 막는 것은 판정의 몫이다.
        assert_eq!(
            got,
            Some(if want { child } else { root.clone() }),
            "{name}, told"
        );
        x.end(&l).await;
        assert_eq!(
            news_of(&m, &head).await,
            want.then_some(root),
            "{name}, news"
        );
    }

    // 감사 줄로만 보는 멈춤 — 담당의 턴도, 넘긴 쪽의 턴도.
    for (name, who, elsewhere, ago, bare, want) in [
        ("stopped after", &second, false, "0 seconds", false, false),
        (
            "lead stopped after",
            &x.bot,
            false,
            "0 seconds",
            false,
            false,
        ),
        (
            "stopped, place unknown",
            &second,
            false,
            "0 seconds",
            true,
            false,
        ),
        (
            "stopped before the call",
            &second,
            false,
            "1 hour",
            false,
            true,
        ),
        (
            "lead stopped before the call",
            &x.bot,
            false,
            "1 hour",
            false,
            true,
        ),
        (
            "stopped in another thread",
            &second,
            true,
            "0 seconds",
            false,
            true,
        ),
        (
            "lead stopped in another thread",
            &x.bot,
            true,
            "0 seconds",
            false,
            true,
        ),
    ] {
        let (head, root, l, m, child, _) = x.failed().await;
        let thread = if elsewhere { &m } else { &head };
        let detail = match bare {
            true => json!({}),
            false => json!({ "channelId": x.ch, "threadRootId": thread }),
        };
        // 채널·스레드가 안 적힌 줄은 뒤의 경우에도 걸리므로 이 경우만 다른 담당의 줄로 확인한 뒤 지운 셈 친다.
        if bare {
            let mut tx = x.pool.begin().await.unwrap();
            sqlx::query("insert into audit_log (action, target, detail) values ('agent.turn.canceled', $1, '{}')")
                .bind(&second.id)
                .execute(&mut *tx)
                .await
                .unwrap();
            let from =
                wake_origin::Stamp::for_test(wake_origin::WakeOrigin::AgentCall, Some(&root));
            let told = wake_origin::told(&mut tx, &from, &x.bot.id, &[&second.id], &head).await;
            assert!(told.is_empty(), "{name}");
            tx.rollback().await.unwrap();
            x.end(&l).await;
            continue;
        }
        x.stop_line(who, detail, ago).await;
        let got = x.tell(&x.bot, &head, &head, &second).await;
        assert_eq!(
            got,
            Some(if want { child } else { root.clone() }),
            "{name}, told"
        );
        x.end(&l).await;
        assert_eq!(
            news_of(&m, &head).await,
            want.then_some(root),
            "{name}, news"
        );
    }

    // 멈춤을 알리는 소식 글.
    let (head, _, l, m, _, _) = x.failed().await;
    x.end(&l).await;
    x.resumed(&second, &m).await;
    let news = x.report(&second, &m, &x.ch, &head).await;
    x.run(
        "update message set meta = '{\"kind\":\"failure\",\"failure\":{\"code\":\"canceled\"}}' where id = $1::uuid",
        &[&news],
    )
    .await;
    let d = x.delegation_of(&m).await;
    let mut c = x.pool.acquire().await.unwrap();
    let s = wake_origin::delegation_news(&mut c, &x.bot.id, &d, &second.id, &news).await;
    assert_eq!(s.work(), None);
}

/// 일이 빈 채 도는 위임자의 턴을 사람이 멈추면 일에는 적히지 않는다 — 그래도 실패로 닫힌 위임의 소식은 그 일을 잇지 않는다.
#[tokio::test]
async fn news_after_the_leads_unmarked_turn_was_stopped_is_blank() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for stopped in [false, true] {
        let (head, root, l, m, _, _) = x.failed().await;
        x.end(&l).await;
        let l = x.resumed(&x.bot, &head).await;
        x.run(
            "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
            &[&l],
        )
        .await;
        if stopped {
            let left = x.stop(&x.bot, &head, &head).await;
            assert!(left.is_some(), "the stop was marked on a work");
            assert_eq!(x.canceled(&root).await, Some(false));
            let detail = json!({ "channelId": x.ch, "threadRootId": head });
            x.stop_line(&x.bot, detail, "0 seconds").await;
        }
        x.end(&l).await;
        x.resumed(&second, &m).await;
        let news = x.report(&second, &m, &x.ch, &head).await;
        let mut c = x.pool.acquire().await.unwrap();
        let d = x.delegation_of(&m).await;
        let s = wake_origin::delegation_news(&mut c, &x.bot.id, &d, &second.id, &news).await;
        assert_eq!(s.work().is_some(), !stopped, "stopped: {stopped}");
    }
}

/// 같은 담당에게 두 사람의 일을 맡겼으면, 실패로 닫힌 위임에 실린 소식이 누구의 일인지 알 수 없다 — 비운다. 같은 사람의 다른 일은 막지 않는다.
#[tokio::test]
async fn news_of_a_failed_piece_is_not_lent_to_another_person() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let other = x.b.0.id.clone();
    // (이름, 뒤 일을 B 가 시켰나, 앞 위임에 더할 문장, 이어지나)
    for (name, by_b, sql, want) in [
        ("same person", false, "", true),
        ("another person", true, "", false),
        (
            "another person, closed by the lead",
            true,
            "update team_delegation_item set outcome = 'closed', closed_reason = 'delegator_close' where delegation_id = $1::uuid",
            false,
        ),
        (
            "same person, another owner",
            false,
            "update auth_work set assignee_owner_id = $2::uuid where delegation_id = $1::uuid",
            false,
        ),
        (
            "same person, owner unknown",
            false,
            "update auth_work set assignee_owner_id = null where delegation_id = $1::uuid",
            false,
        ),
        (
            "failed without a work",
            false,
            "delete from auth_work where delegation_id = $1::uuid",
            false,
        ),
    ] {
        let (head, root, l, first, _, _) = x.failed().await;
        x.end(&l).await;
        let (m, _, l) = x.started(if by_b { &x.b } else { &x.a }, Some(&head)).await;
        let latest = x
            .call(&x.bot, Some(&m), &x.ch, &head, "aw-second", "report")
            .await;
        x.end(&l).await;
        x.fails(&second, &latest, &head).await;
        if !sql.is_empty() {
            let q = format!("with given as (select $2::uuid) {sql}");
            sqlx::query(sqlx::AssertSqlSafe(q))
                .bind(x.delegation_of(&first).await)
                .bind(&other)
                .execute(&x.pool)
                .await
                .unwrap();
        }
        // 앞 위임으로 돌던 턴의 보고가 가장 최근 위임에 실려도 앞 위임의 일이다.
        x.resumed(&second, &first).await;
        let news = x.report(&second, &first, &x.ch, &head).await;
        let mut c = x.pool.acquire().await.unwrap();
        let d = x.delegation_of(&latest).await;
        let s = wake_origin::delegation_news(&mut c, &x.bot.id, &d, &second.id, &news).await;
        assert_eq!(s.work(), want.then_some(root.as_str()), "{name}");
    }
}

/// 일이 안 적힌 옛 위임도 실패로 닫혀 있으면, 소식을 쓴 턴의 일이 그 위임의 담당 일일 때만 잇는다. 그 턴을 모르거나 다른 일로 돌았으면
/// 비우고, 그 턴의 소식이어도 멈춘 기록이 있거나 다른 사람의 일이 섞였으면 비운다.
#[tokio::test]
async fn news_beside_an_older_failed_piece_without_a_work_follows_its_own_turn() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for (name, want) in [
        ("own turn", true),
        ("own turn, asked by another person", true),
        ("own turn, leased again", true),
        ("own turn, leased again without a work", false),
        ("own turn without a work", false),
        ("turn of the older piece", false),
        ("another person's post", false),
        ("the same person's post", false),
        ("no known turn", false),
        ("delegate stopped", false),
        ("lead stopped", false),
        ("piece stopped", false),
        ("asker's work stopped", false),
        ("another person's piece between", false),
    ] {
        let (head, _, l, old, _, _) = x.failed().await;
        x.end(&l).await;
        x.run(
            "delete from auth_work where delegation_id = $1::uuid",
            &[&x.delegation_of(&old).await],
        )
        .await;
        x.run(
            "update secret_turn_lease set auth_work_id = null where cause_message_id = $1::uuid",
            &[&old],
        )
        .await;
        if name == "another person's piece between" {
            let (m, _, l) = x.started(&x.b, Some(&head)).await;
            let theirs = x
                .call(&x.bot, Some(&m), &x.ch, &head, "aw-second", "report")
                .await;
            x.end(&l).await;
            x.fails(&second, &theirs, &head).await;
        }
        let asker = match name {
            "own turn, asked by another person" => &x.b,
            _ => &x.a,
        };
        let (m, root, l) = x.started(asker, Some(&head)).await;
        let latest = x
            .call(&x.bot, Some(&m), &x.ch, &head, "aw-second", "report")
            .await;
        x.end(&l).await;
        x.fails(&second, &latest, &head).await;
        let d = x.delegation_of(&latest).await;

        let lease_again = "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, \
                    thread_root_id, expires_at, ended_at, auth_work_id) \
             select l.token_hash || 'x', l.agent_id, l.operator_id, l.cause_message_id, l.channel_id, l.thread_root_id, \
                    l.expires_at, now(), case when $2 = 'same' then l.auth_work_id end \
               from secret_turn_lease l where l.cause_message_id = $1::uuid";
        let clear =
            "update secret_turn_lease set auth_work_id = null where cause_message_id = $1::uuid";
        let detail = json!({ "channelId": x.ch, "threadRootId": head });
        let cause = match name {
            "turn of the older piece" => old.clone(),
            "another person's post" => x.say(&x.b, Some(&head), "@aw-second go").await,
            "the same person's post" => x.say(&x.a, Some(&head), "@aw-second go").await,
            _ => latest.clone(),
        };
        let turn = match name {
            "another person's post" | "the same person's post" => x.lease_of(&second, &cause).await,
            _ => x.resumed(&second, &cause).await,
        };
        let news = match name {
            "no known turn" => sqlx::query_scalar(
                "insert into message(channel_id, author_id, kind, body, thread_root_id) \
                 values ($1::uuid, $2::uuid, 'user', 'after all', $3::uuid) returning id::text",
            )
            .bind(&x.ch)
            .bind(&second.id)
            .bind(&head)
            .fetch_one(&x.pool)
            .await
            .unwrap(),
            _ => x.report(&second, &cause, &x.ch, &head).await,
        };
        x.end(&turn).await;
        match name {
            "own turn, leased again" => x.run(lease_again, &[&latest, "same"]).await,
            "own turn, leased again without a work" => {
                x.run(lease_again, &[&latest, "blank"]).await
            }
            "own turn without a work" => x.run(clear, &[&latest]).await,
            "delegate stopped" => x.stop_line(&second, detail, "0 seconds").await,
            "lead stopped" => x.stop_line(&x.bot, detail, "0 seconds").await,
            "piece stopped" => {
                x.run(
                    "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, \
                            canceled_via = 'turn_stop' where delegation_id = $1::uuid",
                    &[&d],
                )
                .await
            }
            "asker's work stopped" => {
                x.run(
                    "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, \
                            canceled_via = 'turn_stop' where id = $1::uuid",
                    &[&root],
                )
                .await
            }
            _ => {}
        }
        let mut c = x.pool.acquire().await.unwrap();
        let s = wake_origin::delegation_news(&mut c, &x.bot.id, &d, &second.id, &news).await;
        assert_eq!(s.work(), want.then_some(root.as_str()), "{name}");
    }
}

/// 소식을 쓴 턴으로 위임을 정하는 도우미.
impl World {
    async fn news(&self, call: &str, msg: &str) -> Option<String> {
        let second = self.agent_named("aw-second").await;
        let mut c = self.pool.acquire().await.unwrap();
        wake_origin::delegation_news(&mut c, &self.bot.id, call, &second.id, msg)
            .await
            .work()
            .map(str::to_owned)
    }

    /// 원인 글 `cause` 로 도는 `who` 의 글 하나 — 원인을 모르면 비운다.
    async fn wrote(&self, who: &Account, cause: Option<&str>, root: Option<&str>) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, author_id, kind, body, thread_root_id, cause_message_id) \
             values ($1::uuid, $2::uuid, 'user', 'half way', $3::uuid, $4::uuid) returning id::text",
        )
        .bind(&self.ch)
        .bind(&who.id)
        .bind(root)
        .bind(cause)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn reopen(&self, call: &str) {
        self.run(
            "update team_delegation_item set outcome = null, closed_reason = null, closed_at = null, \
                    closed_by_message_id = null where delegation_id = $1::uuid",
            &[call],
        )
        .await;
    }

    /// 한 스레드에서 같은 담당에게 맡겨 함께 열려 있는 두 위임 — 앞은 A, 뒤는 `who` 가 시켰다.
    async fn side_by_side(&self, who: &(Account, String)) -> [Side; 2] {
        let second = self.agent_named("aw-second").await;
        let (head, root, l, m, work) = self.handed().await;
        self.end(&l).await;
        let (go, later, l) = self.started(who, Some(&head)).await;
        let m2 = self
            .call(&self.bot, Some(&go), &self.ch, &head, "aw-second", "report")
            .await;
        self.end(&l).await;
        let work2 = self.stamped(&m2, &second, "team_delegated").await.unwrap();
        for m in [&m, &m2] {
            self.reopen(&self.delegation_of(m).await).await;
            let l = self.lease_of(&second, m).await;
            self.end(&l).await;
        }
        let call = self.delegation_of(&m).await;
        let call2 = self.delegation_of(&m2).await;
        [
            Side {
                head: head.clone(),
                root,
                m,
                call,
                work,
            },
            Side {
                head,
                root: later,
                m: m2,
                call: call2,
                work: work2,
            },
        ]
    }

    /// 담당의 임대를 하나 더 — 일은 `work`.
    async fn leased_again(&self, cause: &str, work: Option<&str>) {
        sqlx::query(
            "insert into secret_turn_lease select (jsonb_populate_record(s, jsonb_build_object(\
                'id', gen_random_uuid(), 'token_hash', md5(random()::text), 'auth_work_id', $2::text))).* \
               from secret_turn_lease s where s.cause_message_id = $1::uuid",
        )
        .bind(cause)
        .bind(work)
        .execute(&self.pool)
        .await
        .unwrap();
    }
}

/// (머리, 위임자의 일, 위임 글, 위임, 담당의 일).
struct Side {
    head: String,
    root: String,
    m: String,
    call: String,
    work: String,
}

/// 소식은 그것을 쓴 턴의 위임을 건 일로 돌아간다 — 어느 위임에 실려도 같다. 그 위임이 멈췄거나 하나로 정해지지 않으면 비운다.
#[tokio::test]
async fn news_returns_to_the_piece_whose_turn_wrote_it() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for (name, want) in [
        ("both open", true),
        ("the other asked by another person", true),
        ("reported", true),
        ("the other canceled", true),
        ("the other without a work", true),
        ("leased again", true),
        ("stopped before the call", true),
        ("stopped in another thread", true),
        ("canceled", false),
        ("timeout", false),
        ("closed by the lead", false),
        ("closed by the lead after a report", false),
        ("failed", false),
        ("piece stopped", false),
        ("asker's work stopped", false),
        ("delegate stopped", false),
        ("lead stopped", false),
        ("reported, then lead stopped", false),
        ("leases of two works", false),
        ("leased again without a work", false),
        ("no known turn", false),
        ("post deleted", false),
    ] {
        let by = if name.contains("another person") {
            &x.b
        } else {
            &x.a
        };
        let [w, o] = x.side_by_side(by).await;
        let cause = (name != "no known turn").then_some(w.m.as_str());
        let news = x.wrote(&second, cause, Some(&w.head)).await;
        let here = json!({ "channelId": x.ch, "threadRootId": w.head });
        match name {
            "reported" => x.ended_by_post(&w.call, &second, "reported").await,
            "the other canceled" => x.outcome(&o.call, "canceled", None).await,
            "the other without a work" => {
                x.run("delete from auth_work where id = $1::uuid", &[&o.work])
                    .await
            }
            "leased again" => x.leased_again(&w.m, Some(&w.work)).await,
            "leases of two works" => x.leased_again(&w.m, Some(&o.work)).await,
            "leased again without a work" => x.leased_again(&w.m, None).await,
            "stopped before the call" => x.stop_line(&second, here, "1 hour").await,
            "stopped in another thread" => {
                let there = json!({ "channelId": x.ch, "threadRootId": w.m });
                x.stop_line(&second, there, "0 seconds").await;
            }
            "canceled" | "timeout" => x.outcome(&w.call, name, None).await,
            "closed by the lead" => {
                x.outcome(&w.call, "closed", Some("delegator_close")).await;
            }
            "closed by the lead after a report" => {
                x.ended_by_post(&w.call, &second, "closed").await;
            }
            "failed" => x.ended_by_post(&w.call, &second, "failed").await,
            "piece stopped" => x.mark_stopped(&w.work).await,
            "asker's work stopped" => x.mark_stopped(&w.root).await,
            "delegate stopped" => x.stop_line(&second, here, "0 seconds").await,
            "lead stopped" => x.stop_line(&x.bot, here, "0 seconds").await,
            "reported, then lead stopped" => {
                x.ended_by_post(&w.call, &second, "reported").await;
                x.stop_line(&x.bot, here, "0 seconds").await;
            }
            "post deleted" => {
                x.run(
                    "update message set deleted_at = now() where id = $1::uuid",
                    &[&news],
                )
                .await;
            }
            _ => {}
        }
        for carried in [&w.call, &o.call] {
            assert_eq!(
                x.news(carried, &news).await,
                want.then(|| w.root.clone()),
                "{name}, carried by its own: {}",
                carried == &w.call
            );
        }
    }
}

/// 두 위임의 소식이 실제로 쓸어 깨우는 길에서도 저마다 제 일로 돈다.
#[tokio::test]
async fn swept_news_wakes_the_lead_in_the_work_of_its_own_piece() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    x.grant(&x.bot).await;
    for writer in [0, 1] {
        let sides = x.side_by_side(&x.a).await;
        let w = &sides[writer];
        let news = x.wrote(&second, Some(&w.m), Some(&w.head)).await;
        for s in &sides {
            x.run(
                "update team_delegation_item set update_pending_message_id = $2::uuid, \
                        update_pending_at = now() - interval '2 minutes' where delegation_id = $1::uuid",
                &[&s.call, &news],
            )
            .await;
        }
        sweep(&x.pool, true).await.unwrap();
        assert_eq!(
            x.stamped(&news, &x.bot, "delegation_update").await,
            Some(w.root.clone())
        );
        let l = x.lease(&news).await;
        assert_eq!(x.turn(&news).await, Some(w.root.clone()));
        assert_eq!(x.judged(&x.bot, &l).await.0, None);
        x.end(&l).await;
    }
}

/// 실패로 닫힌 위임의 턴이 쓴 소식은 나중에 맡긴 위임에 실려도 그 위임의 일이 되지 않는다. 혼자면 제 일로 돌아간다.
#[tokio::test]
async fn news_of_a_failed_turn_is_judged_by_its_own_piece() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for (name, want) in [
        ("another person's later piece", false),
        ("the same person's later piece ended", true),
        ("lead stopped", false),
    ] {
        let by = if name.starts_with("another") {
            &x.b
        } else {
            &x.a
        };
        let [w, o] = x.side_by_side(by).await;
        x.ended_by_post(&w.call, &second, "failed").await;
        if by.0.id == x.a.0.id {
            x.ended_by_post(&o.call, &second, "done").await;
        }
        if name == "lead stopped" {
            let here = json!({ "channelId": x.ch, "threadRootId": w.head });
            x.stop_line(&x.bot, here, "0 seconds").await;
        }
        let news = x.wrote(&second, Some(&w.m), Some(&w.head)).await;
        for carried in [&w.call, &o.call] {
            assert_eq!(
                x.news(carried, &news).await,
                want.then(|| w.root.clone()),
                "{name}"
            );
        }
    }
}

/// 담당이 이 위임자가 맡긴 일이 아닌 턴에서 쓴 소식은, 시킨 사람과 소유자들이 같을 때만 실린 위임으로 본다.
#[tokio::test]
async fn news_from_a_turn_outside_the_piece_needs_the_same_people() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let theirs = agent(&x.pool, "aw-theirs", &x.b.0).await;
    for (name, want) in [
        ("the same person's post", true),
        ("the same person's post, owner unknown", false),
        ("another person's post", false),
        ("another lead's piece", true),
        ("a piece through another owner's agent", false),
        ("another lead's piece of another person", false),
    ] {
        let (head, root, l, m, _) = x.handed().await;
        x.end(&l).await;
        let call = x.delegation_of(&m).await;
        let by = if name.contains("another person") {
            &x.b
        } else {
            &x.a
        };
        let cause = if name.contains("post") {
            x.say(by, Some(&head), "@aw-second go").await
        } else {
            let lead = if name.contains("another owner") {
                &theirs
            } else {
                &third
            };
            let go = x
                .say(by, Some(&head), &format!("@{} go", lead.handle))
                .await;
            let l = x.lease_of(lead, &go).await;
            let c = x
                .call(lead, Some(&go), &x.ch, &head, "aw-second", "report")
                .await;
            x.end(&l).await;
            c
        };
        let l = x.lease_of(&second, &cause).await;
        x.end(&l).await;
        if name.contains("owner unknown") {
            x.run(
                "update auth_work set assignee_owner_id = null where source_message_id = $1::uuid",
                &[&cause],
            )
            .await;
        }
        let news = x.wrote(&second, Some(&cause), Some(&head)).await;
        assert_eq!(x.news(&call, &news).await, want.then_some(root), "{name}");
    }
}

/// 새 위임으로 대체된 턴의 소식은 끝까지 따라가 이어받은 위임의 일로 돌아간다 — 그 위임이 살아 있을 때만.
#[tokio::test]
async fn news_of_a_replaced_piece_follows_its_living_heir() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for (name, want) in [
        ("open", true),
        ("replaced twice", true),
        ("reported", true),
        ("heir canceled", false),
        ("heir closed by the lead", false),
        ("heir stopped", false),
        ("asker's work stopped", false),
        ("the replaced turn stopped", false),
        ("reported, then lead stopped", false),
        ("heir unknown", false),
    ] {
        let (head, _, l, m, work) = x.handed().await;
        x.end(&l).await;
        let first = x.lease_of(&second, &m).await;
        x.end(&first).await;
        // 다시 맡긴 것은 A 의 다음 글로 깬 턴이다 — 돌아갈 일이 앞 위임의 것과 다르다.
        let (go, root, l) = x.started(&x.a, Some(&head)).await;
        let times = if name == "replaced twice" { 2 } else { 1 };
        let mut heir = String::new();
        for _ in 0..times {
            heir = x
                .call(&x.bot, Some(&go), &x.ch, &head, "aw-second", "report")
                .await;
        }
        x.end(&l).await;
        assert_eq!(x.closed_as(&m).await.as_deref(), Some("superseded"));
        let call = x.delegation_of(&heir).await;
        let heir_work = x.stamped(&heir, &second, "team_delegated").await.unwrap();
        let here = json!({ "channelId": x.ch, "threadRootId": head });
        match name {
            "reported" => x.ended_by_post(&call, &second, "reported").await,
            "heir canceled" => x.outcome(&call, "canceled", None).await,
            "heir closed by the lead" => {
                x.outcome(&call, "closed", Some("delegator_close")).await;
            }
            "heir stopped" => x.mark_stopped(&heir_work).await,
            "asker's work stopped" => x.mark_stopped(&root).await,
            "the replaced turn stopped" => x.mark_stopped(&work).await,
            "reported, then lead stopped" => {
                x.ended_by_post(&call, &second, "reported").await;
                x.stop_line(&x.bot, here, "0 seconds").await;
            }
            "heir unknown" => {
                x.run("delete from auth_work where id = $1::uuid", &[&heir_work])
                    .await;
            }
            _ => {}
        }
        let news = x.wrote(&second, Some(&m), Some(&head)).await;
        assert_eq!(x.news(&call, &news).await, want.then_some(root), "{name}");
    }
}

/// 보고된 위임의 소식은 맡긴 뒤 둘의 턴을 멈춘 기록이 없을 때만 잇는다.
#[tokio::test]
async fn news_after_a_report_needs_no_recorded_stop() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for known in [true, false] {
        for (stopped, ago, want) in [
            (None, "", true),
            (Some(&second), "0 seconds", false),
            (Some(&x.bot), "0 seconds", false),
            (Some(&x.bot), "1 hour", true),
        ] {
            let (head, root, l, m, _) = x.handed().await;
            x.end(&l).await;
            let l = x.lease_of(&second, &m).await;
            x.report(&second, &m, &x.ch, &head).await;
            x.end(&l).await;
            if let Some(who) = stopped {
                let here = json!({ "channelId": x.ch, "threadRootId": head });
                x.stop_line(who, here, ago).await;
            }
            let news = x
                .wrote(&second, known.then_some(m.as_str()), Some(&head))
                .await;
            assert_eq!(
                x.news(&x.delegation_of(&m).await, &news).await,
                want.then_some(root),
                "{known} {ago}"
            );
        }
    }
}

/// 에이전트가 직접 연 스레드의 목적은, 그 글을 쓴 턴의 일과 끝난 턴의 일이 같은 묶음이고 멈춘 기록이 없을 때 끝난 턴의 일을 잇는다.
#[tokio::test]
async fn a_goal_the_agent_wrote_follows_the_ended_turn() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for (name, want) in [
        ("same turn", true),
        ("a later turn of the same thread", true),
        ("a reply in that thread", true),
        ("stopped before the goal's work", true),
        ("the delegate stopped in the first thread", true),
        ("another's terminal closed", true),
        ("no known turn", false),
        ("leased again without a work", false),
        ("a turn of another person", false),
        ("asked in another thread", false),
        ("another person woke the agent there", false),
        ("another agent's post", false),
        ("post deleted", false),
        ("a server line", false),
        ("goal in another thread", false),
        ("goal's work stopped", false),
        ("ended work stopped", false),
        ("stopped here", false),
        ("stopped here, place unknown", false),
        ("another agent stopped here", false),
        ("stopped in the first thread", false),
        ("stopped in the first thread, another channel", false),
        ("a piece below stopped", false),
        ("handed goal", false),
    ] {
        let (head, root, l, m, piece) = x.handed().await;
        let writer = if name == "another agent's post" {
            &second
        } else {
            &x.bot
        };
        let cause = match name {
            "no known turn" => None,
            "another agent's post" => {
                let l = x.lease_of(&second, &m).await;
                x.end(&l).await;
                Some(m.as_str())
            }
            _ => Some(head.as_str()),
        };
        let top = x.wrote(writer, cause, None).await;
        let (mut thread, mut goal) = (top.clone(), top.clone());
        x.end(&l).await;
        let (mut ended, mut lease) = (root.clone(), l);
        let here = json!({ "channelId": x.ch, "threadRootId": top });
        let first = json!({ "channelId": x.ch, "threadRootId": head });
        match name {
            "a later turn of the same thread" | "ended work stopped" => {
                let (_, w, l) = x.started(&x.a, Some(&head)).await;
                x.end(&l).await;
                (ended, lease) = (w, l);
                if name == "ended work stopped" {
                    x.mark_stopped(&ended).await;
                }
            }
            "a reply in that thread" => goal = x.wrote(&x.bot, cause, Some(&top)).await,
            "stopped before the goal's work" => x.stop_line(&x.bot, here, "1 hour").await,
            "the delegate stopped in the first thread" => {
                // 끝난 턴이 넘긴 일이 아닌 다른 에이전트의 멈춤이다.
                let third = x.agent_named("aw-second").await;
                x.run("delete from auth_work where id = $1::uuid", &[&piece])
                    .await;
                x.stop_line(&third, first, "0 seconds").await;
            }
            "another's terminal closed" => {
                let detail =
                    json!({ "channelId": x.ch, "threadRootId": top, "mode": "interactive" });
                x.stop_line(&second, detail, "0 seconds").await;
            }
            "leased again without a work" => x.leased_again(&head, None).await,
            "a turn of another person" => {
                let (_, w, l) = x.started(&x.b, Some(&head)).await;
                x.end(&l).await;
                (ended, lease) = (w, l);
            }
            "asked in another thread" => {
                let (_, w, l) = x.started(&x.a, None).await;
                x.end(&l).await;
                (ended, lease) = (w, l);
            }
            "another person woke the agent there" => {
                x.say(&x.b, Some(&top), "@aw-bot mine too").await;
            }
            "post deleted" => {
                x.run(
                    "update message set deleted_at = now() where id = $1::uuid",
                    &[&top],
                )
                .await;
            }
            "a server line" => {
                x.run(
                    "update message set kind = 'system' where id = $1::uuid",
                    &[&top],
                )
                .await;
            }
            "goal in another thread" => thread = x.wrote(&x.bot, cause, None).await,
            "goal's work stopped" => {
                // 끝난 턴의 일은 살아 있다.
                let (_, w, l) = x.started(&x.a, Some(&head)).await;
                x.end(&l).await;
                (ended, lease) = (w, l);
                x.mark_stopped(&root).await;
            }
            "stopped here" => x.stop_line(&x.bot, here, "0 seconds").await,
            "stopped here, place unknown" => {
                for detail in ["{}", r#"{"via":"delegator"}"#] {
                    let mut tx = x.pool.begin().await.unwrap();
                    sqlx::query("insert into audit_log (action, target, detail) values ('agent.turn.canceled', $1, $2::jsonb)")
                        .bind(&x.bot.id)
                        .bind(detail)
                        .execute(&mut *tx)
                        .await
                        .unwrap();
                    let by = Reminder::TurnEnd(&lease);
                    let got =
                        wake_origin::recalled(&mut tx, &x.bot.id, &thread, by, Some(&goal), None)
                            .await;
                    assert_eq!(got, None, "{name}, {detail}");
                    tx.rollback().await.unwrap();
                }
                continue;
            }
            "another agent stopped here" => x.stop_line(&second, here, "0 seconds").await,
            "stopped in the first thread" => x.stop_line(&x.bot, first, "0 seconds").await,
            "stopped in the first thread, another channel" => {
                let detail = json!({ "channelId": top, "threadRootId": head });
                x.stop_line(&x.bot, detail, "0 seconds").await;
            }
            "a piece below stopped" => x.mark_stopped(&piece).await,
            _ => {}
        }
        let by = Reminder::TurnEnd(&lease);
        let handed = (name == "handed goal").then_some("00000000-0000-4000-8000-000000000001");
        let mut c = x.pool.acquire().await.unwrap();
        let got = wake_origin::recalled(&mut c, &x.bot.id, &thread, by, Some(&goal), handed).await;
        assert_eq!(got, want.then_some(ended), "{name}");
        // 끝난 턴이 없는 훑기는 이 길로 잇지 않는다.
        let got = wake_origin::recalled(
            &mut c,
            &x.bot.id,
            &thread,
            Reminder::Sweep,
            Some(&goal),
            None,
        )
        .await;
        assert_eq!(got, None, "{name}, swept");
    }
}

/// 같은 글이 부름이자 소식이어도 위임자의 턴은 한 일로 돈다 — 일이 안 적힌 옛 실패 위임이 있어도 같다.
#[tokio::test]
async fn a_call_that_is_also_news_of_a_failed_piece_has_one_work() {
    let Some(x) = world().await else { return };
    x.grant(&x.bot).await;
    let second = x.agent_named("aw-second").await;
    let (head, _, l, old, _, _) = x.failed().await;
    x.end(&l).await;
    x.run(
        "delete from auth_work where delegation_id = $1::uuid",
        &[&x.delegation_of(&old).await],
    )
    .await;
    let (m, root, l) = x.started(&x.a, Some(&head)).await;
    let latest = x
        .call(&x.bot, Some(&m), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    x.fails(&second, &latest, &head).await;
    let l = x.resumed(&second, &latest).await;
    let hi = x
        .call(&second, Some(&latest), &x.ch, &head, "aw-bot", "none")
        .await;
    x.end(&l).await;
    x.run(
        "update team_delegation_item set update_pending_message_id = $2::uuid, \
                update_pending_at = now() - interval '2 minutes' where delegation_id = $1::uuid",
        &[&x.delegation_of(&latest).await, &hi],
    )
    .await;
    sweep(&x.pool, true).await.unwrap();
    let l = x.lease(&hi).await;
    assert_eq!(x.turn(&hi).await, Some(root));
    assert_eq!(x.judged(&x.bot, &l).await.0, None);
}

/// 둘 사이의 가장 최근 위임이 실패로 닫힌 것일 때만 부름이 그 일을 잇는다. 다른 사람이 시킨 턴의 부름은 잇지 않는다.
#[tokio::test]
async fn only_the_latest_failed_piece_of_the_same_person_is_followed() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    // 그 뒤에 `reply` 로 맡긴 것이 열려 있거나, 멈췄거나, 보고로 끝났다. 소식은 멈춘 때만 빈다.
    for (outcome, news_ok) in [
        (None, true),
        (Some("canceled"), false),
        (Some("reported"), true),
    ] {
        let (head, root, l, m, _, _) = x.failed().await;
        let (later, _) = x.again(&head, "reply").await;
        let d = x.delegation_of(&later).await;
        match outcome {
            Some("reported") => x.ended_by_post(&d, &second, "reported").await,
            Some(o) => x.outcome(&d, o, None).await,
            None => {}
        }
        let got = x.tell(&x.bot, &head, &head, &second).await;
        assert_eq!(got, Some(root.clone()), "{outcome:?}, told");
        x.end(&l).await;
        let news: String = sqlx::query_scalar(
            "insert into message(channel_id, author_id, kind, body, thread_root_id) \
             values ($1::uuid, $2::uuid, 'user', 'after all', $3::uuid) returning id::text",
        )
        .bind(&x.ch)
        .bind(&second.id)
        .bind(&head)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        let mut c = x.pool.acquire().await.unwrap();
        let d = x.delegation_of(&m).await;
        let s = wake_origin::delegation_news(&mut c, &x.bot.id, &d, &second.id, &news).await;
        assert_eq!(s.work().is_some(), news_ok, "{outcome:?}, news");
    }

    // 다시 맡긴 것도 실패했으면 나중 것의 일이다.
    let (head, _, l, _, child, _) = x.failed().await;
    let (m, newer) = x.again(&head, "report").await;
    x.fails(&second, &m, &head).await;
    let got = x.tell(&x.bot, &head, &head, &second).await;
    assert_eq!(got, Some(newer));
    assert_ne!(got, Some(child));
    x.end(&l).await;

    // B 가 시킨 턴이 A 의 일을 이어 주지 않는다.
    let (head, _, l, _, _, _) = x.failed().await;
    x.end(&l).await;
    let (m, theirs, l) = x.started(&x.b, Some(&head)).await;
    assert_eq!(x.tell(&x.bot, &m, &head, &second).await, Some(theirs));
    x.end(&l).await;
}

/// 담당이 자기 글로 끝낸 위임(실패·보고 뒤 닫힘)이나 살아 있는 일로 대체된 위임 아래에서도 위쪽 담당은 제 일로 돌아간다 — 머리 주인이 답글로 깰
/// 때도, 알리는 부름으로 불릴 때도. 이어받은 일이나 뿌리가 멈췄으면 아니다.
#[tokio::test]
async fn the_way_up_follows_whether_the_work_is_alive() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    for (how, back) in [
        ("failed", true),
        ("closed", true),
        ("replaced", true),
        ("replaced twice", true),
        ("last heir stopped", false),
        ("last heir canceled", false),
        ("replaced, root stopped", false),
    ] {
        let b = x.below(&second, &third).await;
        let mid = x.stamped(&b.given, &second, "team_delegated").await;
        let mut last = b.given.clone();
        if ["failed", "closed"].contains(&how) {
            let d = x.delegation_of(&b.given).await;
            x.ended_by_post(&d, &second, how).await;
        } else {
            let task: String = sqlx::query_scalar(
                "select source_message_id::text from auth_work where id = $1::uuid",
            )
            .bind(&b.root)
            .fetch_one(&x.pool)
            .await
            .unwrap();
            let l = x.resumed(&x.bot, &task).await;
            for _ in 0..if how == "replaced" { 1 } else { 2 } {
                let next = x
                    .call(&x.bot, Some(&task), &x.ch, &b.head, "aw-second", "report")
                    .await;
                assert_eq!(x.closed_as(&last).await.as_deref(), Some("superseded"));
                last = next;
            }
            x.end(&l).await;
        }
        match how {
            "last heir stopped" => {
                let heir = x.stamped(&last, &second, "team_delegated").await.unwrap();
                x.mark_stopped(&heir).await;
            }
            "last heir canceled" => {
                x.outcome(&x.delegation_of(&last).await, "canceled", None)
                    .await;
            }
            "replaced, root stopped" => x.mark_stopped(&b.root).await,
            _ => {}
        }
        let l = x.resumed(&second, &b.given).await;
        let told = x.tell(&second, &b.given, &b.head, &x.bot).await;
        x.end(&l).await;
        let own = if back { Some(b.root.clone()) } else { mid };
        assert_eq!(told, own, "{how}, told");
        let r = x.reports(&third, &b.passed, &b.head).await;
        assert_eq!(
            x.stamped(&r, &x.bot, "thread_reply").await,
            Some(if back { b.root } else { b.leaf }),
            "{how}, reply"
        );
    }
}

/// 대체된 뒤에도 도는 턴은 이어받은 일이 살아 있는 동안 머지와 도구 줄을 쓴다. 옛 턴이든 이어받은 턴이든 멈추면 옛 턴의 둘 다 닫힌다.
#[tokio::test]
async fn a_replaced_turn_is_judged_with_its_heirs() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let second = x.agent_named("aw-second").await;
    for how in ["old", "heir", "last heir", "root"] {
        let (head, root, l, m, old) = x.handed().await;
        x.open_line(&head, "{}", "button").await;
        x.tool_line(&head, "{}", "").await;
        let mine = x.lease_of(&second, &m).await;
        let (next, heir) = x.again(&head, "report").await;
        let (mut cause, mut work) = (next, heir);
        if how != "heir" {
            (cause, work) = x.again(&head, "report").await;
        }
        assert_eq!(x.canceled(&old).await, Some(false), "{how}");
        let (s, d) = x.merges(&second, &mine).await;
        assert_eq!(s, 200, "{how}: {d}");
        assert_eq!(x.rules(&second, &m).await, [RULE], "{how}");

        let theirs = x.lease_of(&second, &cause).await;
        let stopped = match how {
            "old" => {
                assert_eq!(x.stop(&second, &head, &m).await, None);
                &old
            }
            "root" => {
                assert_eq!(x.stop(&x.bot, &head, &head).await, None);
                &root
            }
            _ => {
                assert_eq!(x.stop(&second, &head, &cause).await, None);
                &work
            }
        };
        assert_eq!(
            x.canceled_via(stopped).await.as_deref(),
            Some("turn_stop"),
            "{how}"
        );
        assert_eq!(x.canceled(&old).await, Some(true), "{how}");
        let (s, d) = x.merges(&second, &mine).await;
        assert_eq!(
            (s, d["work"]["closed"].as_str()),
            (403, Some("canceled")),
            "{how}: {d}"
        );
        assert!(x.rules(&second, &m).await.is_empty(), "{how}");
        for l in [&theirs, &mine, &l] {
            x.end(l).await;
        }
    }
}

/// 다른 스레드에서 시킨 일로 대체돼도 옛 턴은 제 뿌리의 위임장만 쓴다 — 새 뿌리에만 있는 줄은 쓰지 못하고, 제 위임장이 끝났으면 닫힌다.
#[tokio::test]
async fn a_replaced_turn_keeps_to_the_mandate_of_its_own_root() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    let second = x.agent_named("aw-second").await;
    let (head, _, l, m, old) = x.handed().await;
    let mine = x.lease_of(&second, &m).await;
    let (far, _, lf) = x.started(&x.a, None).await;
    let next = x
        .call(&x.bot, Some(&far), &x.ch, &head, "aw-second", "report")
        .await;
    assert_eq!(x.closed_as(&m).await.as_deref(), Some("superseded"));
    assert_eq!(x.canceled(&old).await, Some(false));
    x.open_line(&far, "{}", "button").await;
    let theirs = x.lease_of(&second, &next).await;
    assert_eq!(x.merges(&second, &theirs).await.0, 200);
    let (s, d) = x.merges(&second, &mine).await;
    assert_eq!((s, d["work"]["closed"].as_str()), (403, Some("no_line")));
    x.open_line(&head, "{}", "button").await;
    assert_eq!(x.merges(&second, &mine).await.0, 200);
    x.run(
        "update mandate set ended_at = now(), end_reason = 'owner' where root_message_id = $1::uuid",
        &[&head],
    )
    .await;
    let (s, d) = x.merges(&second, &mine).await;
    assert_eq!(
        (s, d["work"]["closed"].as_str()),
        (403, Some("ended_before"))
    );
    for l in [&theirs, &mine, &lf, &l] {
        x.end(l).await;
    }
}

/// 행이 없는 일이 사슬에 있으면 살아 있다고 하지 않는다 — 제 위쪽이든 이어받은 일의 위쪽이든. 멈춘 것이 함께 있으면 멈춤이다.
#[tokio::test]
async fn a_missing_row_never_reads_as_alive() {
    let Some(x) = world().await else { return };
    let gone = "delete from auth_work where id = $1::uuid";
    let (_, root, l, _, child) = x.handed().await;
    x.end(&l).await;
    x.run(gone, &[&root]).await;
    assert_eq!(x.canceled(&child).await, None);
    x.mark_stopped(&child).await;
    assert_eq!(x.canceled(&child).await, Some(true));

    // 이어받은 일의 위쪽 — 소유자들을 끝까지 견줄 수 없어 이어받은 것으로 세지 않는다.
    let (head, _, l, _, old) = x.handed().await;
    x.end(&l).await;
    let (far, above, l) = x.started(&x.a, None).await;
    x.call(&x.bot, Some(&far), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    assert_eq!(x.canceled(&old).await, Some(false));
    x.run(gone, &[&above]).await;
    assert_eq!(x.canceled(&old).await, Some(true));
}

/// 멈춤을 보는 읽기는 바깥 트랜잭션의 JIT 설정을 바꾸지 않는다.
#[tokio::test]
async fn telling_leaves_the_transaction_settings_alone() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l, _, child) = x.handed().await;
    x.end(&l).await;
    for jit in ["on", "off"] {
        let mut tx = x.pool.begin().await.unwrap();
        sqlx::query("select set_config('jit', $1, true)")
            .bind(jit)
            .execute(&mut *tx)
            .await
            .unwrap();
        let from = wake_origin::Stamp::for_test(wake_origin::WakeOrigin::AgentCall, Some(&root));
        let told = wake_origin::told(&mut tx, &from, &x.bot.id, &[&second.id], &head).await;
        assert_eq!(told[0].stamp().work(), Some(child.as_str()));
        let now: String = sqlx::query_scalar("select current_setting('jit')")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        assert_eq!(now, jit);
    }
}

/// 머지 판정이 일을 볼 때(`core::merge_work_judge`) 도우미 — 머지 판정 길을 끝까지 돈다.
impl World {
    /// 임대 `lease` 로 도는 `who` 가 머지를 청한다 — (상태, 가장 새 머지 감사의 detail).
    async fn merges(&self, who: &Account, lease: &str) -> (u16, Value) {
        const TOKEN: &str = "aw-lease-token";
        sqlx::query("update secret_turn_lease set token_hash = $2 where id = $1::uuid")
            .bind(lease)
            .bind(harkroom_server::auth::hash_token(TOKEN))
            .execute(&self.pool)
            .await
            .unwrap();
        let o = json!({ "leaseId": lease, "token": TOKEN, "repo": "o/r", "number": 7, "headSha": HEAD });
        let r = harkroom_server::core::merge_checks::decide_with_all_pools(
            &self.pool,
            &who.id,
            &self.operator,
            &o,
        )
        .await
        .unwrap()
        .expect("not answered");
        let detail: Value = sqlx::query_scalar(
            "select detail from audit_log where actor_id = $1::uuid and action in ('repo.merge.checked', 'repo.merge.denied') \
              order by id desc limit 1",
        )
        .bind(&who.id)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        (r.status().as_u16(), detail)
    }

    /// 임대 `lease` 의 거절에 A 가 준, 이 PR·이 head 의 1회 승인.
    async fn approve_once(&self, root: &str, lease: &str) {
        self.run(
            "with d as (insert into merge_denial(agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, expires_at, reason) \
               values ($1::uuid, 'repo:o/r', 7, $2, $3::uuid, $4::uuid, $6::uuid, now() + interval '1 hour', 'no_mandate_line') returning *) \
             insert into merge_approval(denial_id, agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, approved_by, expires_at) \
             select d.id, d.agent_id, d.scope, d.pr_number, d.head_sha, d.channel_id, d.thread_root_id, $5::uuid, d.expires_at from d",
            &[&self.bot.id, HEAD, &self.ch, root, &self.a.0.id, lease],
        )
        .await;
    }

    /// `head` 의 위임장에 에이전트를 적지 않은 머지 줄을 넣는다.
    async fn open_line(&self, head: &str, limits: &str, via: &str) -> String {
        sqlx::query_scalar(
            "insert into mandate_line(mandate_id, cap, scope, limits, granted_by, via) \
             select id, 'merge', 'repo:o/r', $2::jsonb, $3::uuid, $4 from mandate where root_message_id = $1::uuid and ended_at is null \
             returning id::text",
        )
        .bind(head)
        .bind(limits)
        .bind(&self.a.0.id)
        .bind(via)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

/// 넘겨받은 에이전트도 뿌리의 줄로 머지하고, 감사에 뿌리·사슬·줄·깨운 글·끼어든 글이 남는다. 줄을 빼거나 위임장이 끝나거나 일이 멈추면
/// 아래 에이전트의 머지도 거절된다.
#[tokio::test]
async fn a_merge_is_judged_by_the_root_of_its_work() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    let second = x.agent_named("aw-second").await;
    for (how, want) in [
        ("line", "no_line"),
        ("mandate", "ended_before"),
        ("work", "canceled"),
    ] {
        let (head, root, l) = x.started(&x.a, None).await;
        let line = x.open_line(&head, "{}", "button").await;
        let given = x
            .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
            .await;
        let l2 = x.lease_of(&second, &given).await;
        x.say(&x.b, Some(&head), "hello").await;
        let (s, d) = x.merges(&second, &l2).await;
        assert_eq!(s, 200, "{d}");
        let w = &d["work"];
        assert_eq!(
            (&w["root"], &w["lineId"], &w["lineNamed"], &w["closed"]),
            (&json!(root), &json!(line), &json!(false), &Value::Null)
        );
        let agents: Vec<_> = w["chain"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| (c["agentId"].clone(), c["ownerId"].clone()))
            .collect();
        assert_eq!(
            agents,
            [
                (json!(second.id), json!(x.a.0.id)),
                (json!(x.bot.id), json!(x.a.0.id))
            ]
        );
        assert_eq!(
            w["wokenBy"],
            json!({ "messageId": given, "authorId": x.bot.id })
        );
        assert_eq!(w["othersSpoke"], true);
        assert_eq!(d["mandateId"], w["mandateId"]);
        match how {
            "line" => x.run("update mandate_line set revoked_at = now() where id = $1::uuid", &[&line]).await,
            "mandate" => x.run("update mandate set ended_at = now(), end_reason = 'owner' where root_message_id = $1::uuid", &[&head]).await,
            _ => x.run("update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid", &[&root, &x.a.0.id]).await,
        }
        let (s, d) = x.merges(&second, &l2).await;
        assert_eq!((s, d["work"]["closed"].as_str()), (403, Some(want)), "{d}");
        assert_eq!(d["code"], "no_mandate_line");
        x.end(&l2).await;
        x.end(&l).await;
    }
}

/// 새 판정이 닫으면 임대의 위임장에 맞는 줄이 있어도 거절이다. 범위 줄은 머지를 열지 않고, 한 번짜리 줄은 한 번만 쓰인다.
#[tokio::test]
async fn a_closed_judgement_has_no_other_way() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    let (head, _, l) = x.started(&x.a, None).await;
    x.open_line(&head, "{}", harkroom_server::core::merge_scope::VIA)
        .await;
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!((s, d["work"]["closed"].as_str()), (403, Some("no_line")));

    x.open_line(&head, r#"{"uses":1}"#, "button").await;
    assert_eq!(x.merges(&x.bot, &l).await.0, 200);
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!((s, d["work"]["closed"].as_str()), (403, Some("no_line")));

    // 임대에는 위임장이 있고 그 위임장에 맞는 줄도 있지만, 일이 비었다.
    x.open_line(&head, "{}", "button").await;
    assert_eq!(x.merges(&x.bot, &l).await.0, 200);
    x.run(
        "update secret_turn_lease set auth_work_id = null, \
             mandate_id = (select id from mandate where root_message_id = $2::uuid) where id = $1::uuid",
        &[&l, &head],
    )
    .await;
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!((s, d["work"]["closed"].as_str()), (403, Some("no_work")));
}

/// 회차 줄까지 있는 자동화 — 임대를 낼 때 자동화 위임장이 선다.
impl World {
    async fn automation_run(&self) -> String {
        let post = self.say(&self.a, None, "@aw-bot run").await;
        let auto: String = sqlx::query_scalar(
            "insert into automation(owner_id, channel_id, name, body, trigger, approved_at, enabled, mandate_session_at) \
             values ($1::uuid, $2::uuid, 'n', 'b', '{}'::jsonb, now(), true, now()) returning id::text",
        )
        .bind(&self.a.0.id)
        .bind(&self.ch)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        self.run(
            "update message set mandate_id = null, meta = jsonb_build_object('automation', jsonb_build_object('id', $2::text)) where id = $1::uuid",
            &[&post, &auto],
        )
        .await;
        self.run(
            "delete from mandate where root_message_id = $1::uuid",
            &[&post],
        )
        .await;
        self.run(
            "insert into automation_run(automation_id, event_key, trigger_kind, status, message_id, initiated_by) \
             values ($1::uuid, 'k', 'schedule', 'sent', $2::uuid, null)",
            &[&auto, &post],
        )
        .await;
        self.run(
            "update wake set auth_work_id = null, origin = 'automation' where message_id = $1::uuid",
            &[&post],
        )
        .await;
        post
    }
}

/// 자동화 글로 깬 턴과 그 턴이 넘긴 일은 자동화 위임장·상시 허락이 살아 있어도 머지하지 못하고, 거절은 자동화 표지를 싣는다.
/// 그 PR·head 의 1회 승인만 한 번 통한다. 그 스레드에 위임장이 없으면 답글로 시켜도 거절이다.
#[tokio::test]
async fn an_automation_turn_merges_only_with_a_one_time_approval() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    let second = x.agent_named("aw-second").await;
    x.grant(&x.bot).await;
    x.grant(&second).await;
    let post = x.automation_run().await;
    let l = x.lease(&post).await;
    let live: i64 = sqlx::query_scalar(
        "select count(*) from mandate m join secret_turn_lease l on l.mandate_id = m.id \
          where l.id = $1::uuid and m.automation_id is not null and m.ended_at is null",
    )
    .bind(&l)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(live, 1);
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!(
        (s, d["work"]["closed"].as_str()),
        (403, Some("no_work")),
        "{d}"
    );
    assert_eq!(d["work"]["automation"], true);

    let given = x
        .call(&x.bot, Some(&post), &x.ch, &post, "aw-second", "report")
        .await;
    let l2 = x.lease_of(&second, &given).await;
    let (s, d) = x.merges(&second, &l2).await;
    assert_eq!(s, 403, "{d}");
    assert_eq!(d["work"]["automation"], true);

    // 1회 승인은 이 판정보다 먼저 본다 — 승인 소모(쓰기 풀)는 이 시험 길에 없어 답이 비는 것으로 그 길에 들어섰음을 안다.
    x.approve_once(&post, &l).await;
    let o = |head: &str| json!({ "leaseId": l, "token": "aw-lease-token", "repo": "o/r", "number": 7, "headSha": head });
    let decide = harkroom_server::core::merge_checks::decide_with_all_pools;
    let r = decide(&x.pool, &x.bot.id, &x.operator, &o(HEAD))
        .await
        .unwrap();
    assert!(r.is_none());
    let r = decide(&x.pool, &x.bot.id, &x.operator, &o(&"b".repeat(40)))
        .await
        .unwrap();
    assert_eq!(r.unwrap().status().as_u16(), 403);
    x.end(&l).await;

    let reply = x.say(&x.a, Some(&post), "@aw-bot merge it").await;
    let l = x.lease(&reply).await;
    x.run(
        "delete from merge_approval where agent_id = $1::uuid",
        &[&x.bot.id],
    )
    .await;
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!(
        (s, d["work"]["closed"].as_str()),
        (403, Some("no_mandate")),
        "{d}"
    );
    assert_eq!(d["work"]["automation"], true);
}

/// 자동화 글로 깬 턴은 임대에 어떤 위임장이 적혀 있든 일이 없으면 머지하지 못한다 — 맞는 줄과 상시 허락이 있어도 그렇다.
#[tokio::test]
async fn an_automation_turn_is_judged_by_its_work_not_its_mandate() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    x.grant(&x.bot).await;
    let post = x.say(&x.a, None, "@aw-bot run").await;
    x.open_line(&post, "{}", "button").await;
    x.run(
        "update message set meta = jsonb_build_object('automation', jsonb_build_object('id', gen_random_uuid()::text)) where id = $1::uuid",
        &[&post],
    )
    .await;
    x.run(
        "update wake set auth_work_id = null, origin = 'automation' where message_id = $1::uuid",
        &[&post],
    )
    .await;
    let l = x.lease(&post).await;
    let plain: i64 = sqlx::query_scalar(
        "select count(*) from mandate m join secret_turn_lease l on l.mandate_id = m.id \
          where l.id = $1::uuid and m.automation_id is null and m.ended_at is null",
    )
    .bind(&l)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(plain, 1);
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!(
        (s, d["work"]["closed"].as_str()),
        (403, Some("no_work")),
        "{d}"
    );
    assert_eq!(d["work"]["automation"], true);
}

/// 자동화 글에 단 사람 답글은 그 사람의 새 일이다 — 스레드의 위임장을 맡긴 본인이면 줄로 머지하고, 줄이 없으면 `no_line` 이다. 다른 사람의
/// 답글은 줄이 있어도 거절이다.
#[tokio::test]
async fn a_reply_below_an_automation_is_judged_as_that_persons_work() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    let post = x.say(&x.a, None, "@aw-bot run").await;
    x.run(
        "update message set meta = jsonb_build_object('automation', jsonb_build_object('id', gen_random_uuid()::text)) where id = $1::uuid",
        &[&post],
    )
    .await;
    x.run(
        "update wake set auth_work_id = null, origin = 'automation' where message_id = $1::uuid",
        &[&post],
    )
    .await;

    let (_, root, l) = x.started(&x.a, Some(&post)).await;
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!(
        (s, d["work"]["closed"].as_str()),
        (403, Some("no_line")),
        "{d}"
    );
    assert_eq!(d["work"]["automation"], true);
    let line = x.open_line(&post, "{}", "button").await;
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!(s, 200, "{d}");
    assert_eq!(
        (&d["work"]["root"], &d["work"]["lineId"]),
        (&json!(root), &json!(line))
    );
    x.end(&l).await;

    let (_, _, l) = x.started(&x.b, Some(&post)).await;
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!(
        (s, d["work"]["closed"].as_str()),
        (403, Some("other_delegator")),
        "{d}"
    );
}

/// 자동화 글로 깬 턴이 넘긴 일에서 세운 카드에 사람이 답해도 그 턴에는 일이 없다 — 상시 허락이 있어도 거절이고, 그 PR·head 의 1회 승인만 통한다.
#[tokio::test]
async fn answering_a_card_below_an_automation_does_not_open_merges() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    let second = x.agent_named("aw-second").await;
    x.grant(&x.bot).await;
    let post = x.say(&x.a, None, "@aw-second run").await;
    x.run(
        "update message set meta = jsonb_build_object('automation', jsonb_build_object('id', gen_random_uuid()::text)) where id = $1::uuid",
        &[&post],
    )
    .await;
    x.run(
        "update wake set auth_work_id = null, origin = 'automation' where message_id = $1::uuid",
        &[&post],
    )
    .await;
    x.lease_of(&second, &post).await;
    let given = x
        .call(&second, Some(&post), &x.ch, &post, "aw-bot", "report")
        .await;
    let l = x.lease(&given).await;
    let card = x.ask(&post, &given).await;
    x.end(&l).await;
    x.answer(&card, &x.a.0.id).await;

    let l = x.lease(&card).await;
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!(
        (s, d["work"]["closed"].as_str()),
        (403, Some("no_work")),
        "{d}"
    );
    x.approve_once(&post, &l).await;
    // 승인 소모(쓰기 풀)는 이 시험 길에 없다 — 답이 비면 1회 승인 길에 들어선 것이다.
    for (head, once) in [(HEAD.to_owned(), true), ("b".repeat(40), false)] {
        let o = json!({ "leaseId": l, "token": "aw-lease-token", "repo": "o/r", "number": 7, "headSha": head });
        let r = harkroom_server::core::merge_checks::decide_with_all_pools(
            &x.pool,
            &x.bot.id,
            &x.operator,
            &o,
        )
        .await
        .unwrap();
        assert_eq!(r.is_none(), once);
        if let Some(r) = r {
            assert_eq!(r.status().as_u16(), 403);
        }
    }
}

/// 턴에 싣는 위임장 도구 줄을 일로 찾을 때(`core::tool_work_judge`) 도우미 — `GET /agent/tool-allows` 의 답을 본다.
const RULE: &str = "Bash(git status:*)";

impl World {
    /// 원인 글 `cause` 로 도는 `who` 의 턴에 싣는 규칙.
    async fn rules(&self, who: &Account, cause: &str) -> Vec<String> {
        self.rules_in(who, cause, &self.ch).await
    }

    async fn rules_in(&self, who: &Account, cause: &str, ch: &str) -> Vec<String> {
        let v = self.allows(who, cause, ch).await;
        assert_eq!(v["rules"], v["reach"]);
        serde_json::from_value(v["rules"].clone()).unwrap()
    }

    /// `GET /agent/tool-allows` 의 답 그대로.
    async fn allows(&self, who: &Account, cause: &str, ch: &str) -> Value {
        use harkroom_server::auth::{Auth, Operator, RequireAccount};
        let auth = Auth {
            account: Some(who.clone()),
            operator: Some(Operator {
                id: self.operator.clone(),
                owner_account_id: self.a.0.id.clone(),
                name: "aw".into(),
            }),
            ..Default::default()
        };
        let r = harkroom_server::core::grant_reads::tool_allows(
            axum::extract::State(std::sync::Arc::new(self.pool.clone())),
            RequireAccount(who.clone(), auth),
            axum::extract::RawQuery(Some(format!("channelId={ch}&cause={cause}"))),
        )
        .await;
        assert_eq!(r.status().as_u16(), 200);
        let b = http_body_util::BodyExt::collect(r.into_body())
            .await
            .unwrap()
            .to_bytes();
        serde_json::from_slice(&b).unwrap()
    }

    /// `head` 의 살아 있는 위임장에 A 가 더한 도구 줄. `only` 가 비면 에이전트를 적지 않는다.
    async fn tool_line(&self, head: &str, limits: &str, only: &str) -> String {
        sqlx::query_scalar(
            "insert into mandate_line(mandate_id, cap, scope, limits, granted_by, via, agent_ids) \
             select id, 'tool', $5, $2::jsonb, $3::uuid, 'button', case when $4 <> '' then array[$4::uuid] end \
               from mandate where root_message_id = $1::uuid and ended_at is null returning id::text",
        )
        .bind(head)
        .bind(limits)
        .bind(&self.a.0.id)
        .bind(only)
        .bind(RULE)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 자동화 회차 글 — 스레드에는 A 의 위임장이 서 있고, `handle` 이 깬다.
    async fn automation_post(&self, handle: &str) -> String {
        let post = self.say(&self.a, None, &format!("@{handle} run")).await;
        self.run(
            "update message set meta = jsonb_build_object('automation', jsonb_build_object('id', gen_random_uuid()::text)) where id = $1::uuid",
            &[&post],
        )
        .await;
        self.run(
            "update wake set auth_work_id = null, origin = 'automation' where message_id = $1::uuid",
            &[&post],
        )
        .await;
        post
    }

    /// 임대 `lease` 에 `head` 스레드의 위임장을 적는다 — 임대의 위임장이 답에 영향을 주지 않는지 볼 때.
    async fn pin(&self, lease: &str, head: &str) {
        self.run(
            "update secret_turn_lease set mandate_id = (select id from mandate where root_message_id = $2::uuid and ended_at is null) where id = $1::uuid",
            &[lease, head],
        )
        .await;
    }
}

/// 켜기 전에는 임대의 위임장을 그대로 본다 — 일이 비어도, 멈춰도 답이 같다.
#[tokio::test]
async fn tool_lines_are_unchanged_until_they_are_judged_by_work() {
    let Some(x) = world().await else { return };
    let (head, root, l) = x.started(&x.a, None).await;
    x.tool_line(&head, "{}", "").await;
    assert_eq!(x.rules(&x.bot, &head).await, [RULE]);
    x.run(
        "update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid",
        &[&root, &x.a.0.id],
    )
    .await;
    assert_eq!(x.rules(&x.bot, &head).await, [RULE]);
    x.run(
        "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
        &[&l],
    )
    .await;
    assert_eq!(x.rules(&x.bot, &head).await, [RULE]);
}

/// 같은 채널에서 넘겨받은 에이전트도 뿌리 위임장의 줄을 싣는다. 에이전트가 적힌 줄은 그 에이전트만, 다른 채널로 넘긴 일에는 싣지 않는다.
/// 줄을 빼거나 위임장이 끝나거나 일이 멈추면 빠진다.
#[tokio::test]
async fn tool_lines_follow_the_root_of_the_work() {
    let Some(x) = world().await else { return };
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let second = x.agent_named("aw-second").await;
    for how in ["line", "mandate", "work"] {
        let (head, root, l) = x.started(&x.a, None).await;
        let line = x.tool_line(&head, "{}", "").await;
        // 넘겨받은 턴의 임대에 위임장이 없어도 뿌리에서 찾는다.
        let side = x.say(&x.a, None, "another thread").await;
        let given = x
            .call(&x.bot, Some(&head), &x.ch, &side, "aw-second", "report")
            .await;
        let l2 = x.lease_of(&second, &given).await;
        x.run(
            "update secret_turn_lease set mandate_id = null where id = $1::uuid",
            &[&l2],
        )
        .await;
        assert_eq!(x.rules(&x.bot, &head).await, [RULE], "{how}");
        assert_eq!(x.rules(&second, &given).await, [RULE], "{how}");
        match how {
            "line" => x.run("update mandate_line set revoked_at = now() where id = $1::uuid", &[&line]).await,
            "mandate" => x.run("update mandate set ended_at = now(), end_reason = 'owner' where root_message_id = $1::uuid", &[&head]).await,
            _ => x.run("update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid", &[&root, &x.a.0.id]).await,
        }
        assert!(x.rules(&x.bot, &head).await.is_empty(), "{how}");
        assert!(x.rules(&second, &given).await.is_empty(), "{how}");
        x.end(&l2).await;
        x.end(&l).await;
    }

    let (head, _, _) = x.started(&x.a, None).await;
    x.tool_line(&head, "{}", &x.bot.id).await;
    let given = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    let l2 = x.lease_of(&second, &given).await;
    assert_eq!(x.rules(&x.bot, &head).await, [RULE]);
    assert!(x.rules(&second, &given).await.is_empty());
    x.end(&l2).await;

    x.tool_line(&head, "{}", "").await;
    let far: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('aw-far', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let far_head: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
    )
    .bind(&far)
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let given = x
        .call(&x.bot, Some(&head), &far, &far_head, "aw-second", "report")
        .await;
    let l2 = x.lease_of(&second, &given).await;
    // 일은 뿌리에 닿지만(머지는 열린다) 도구 줄은 채널을 넘지 않는다.
    let (_, seen) = x.judged(&second, &l2).await;
    assert!(seen.mandate.is_some());
    assert!(x.rules_in(&second, &given, &far).await.is_empty());
    // 턴의 채널이 아닌 채널로 물어도 없다.
    assert!(x.rules(&second, &given).await.is_empty());
}

/// 판정이 닫으면 임대의 위임장에 맞는 줄이 있어도 싣지 않는다 — 빈 일, 모르는 출처, 다른 사람의 글, 끝난 임대. 한 번짜리·턴 하나짜리 줄의
/// 조건은 그대로다.
#[tokio::test]
async fn closed_tool_lines_have_no_other_way() {
    let Some(x) = world().await else { return };
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let (head, _, l) = x.started(&x.a, None).await;
    x.tool_line(&head, r#"{"uses":1}"#, "").await;
    x.tool_line(
        &head,
        r#"{"turnCause":"00000000-0000-4000-8000-000000000000"}"#,
        "",
    )
    .await;
    x.tool_line(&head, r#"{"until":"2020-01-01T00:00:00.000Z"}"#, "")
        .await;
    assert!(x.rules(&x.bot, &head).await.is_empty());
    let this = format!(r#"{{"turnCause":"{head}"}}"#);
    x.tool_line(&head, &this, "").await;
    assert_eq!(x.rules(&x.bot, &head).await, [RULE]);
    x.tool_line(&head, "{}", "").await;

    x.run(
        "update wake set auth_work_id = null, origin = 'unrecorded' where message_id = $1::uuid",
        &[&head],
    )
    .await;
    assert!(x.rules(&x.bot, &head).await.is_empty());
    x.run(
        "update wake set origin = 'human_post' where message_id = $1::uuid",
        &[&head],
    )
    .await;
    assert_eq!(x.rules(&x.bot, &head).await, [RULE]);
    x.run(
        "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
        &[&l],
    )
    .await;
    x.pin(&l, &head).await;
    assert!(x.rules(&x.bot, &head).await.is_empty());
    x.end(&l).await;

    let (theirs, _, l) = x.started(&x.b, Some(&head)).await;
    x.pin(&l, &head).await;
    assert!(x.rules(&x.bot, &theirs).await.is_empty());
    x.end(&l).await;

    let (mine, _, l) = x.started(&x.a, Some(&head)).await;
    assert_eq!(x.rules(&x.bot, &mine).await, [RULE]);
    x.end(&l).await;
    assert!(x.rules(&x.bot, &mine).await.is_empty());
}

/// 자동화 글로 깬 턴, 그 턴이 넘긴 일, 그 보고로 다시 깬 턴은 임대에 적힌 위임장의 줄을 싣지 않는다. 스레드의 위임장을 맡긴 사람의
/// 답글은 싣고, 그 줄은 다음 회차의 스레드에 닿지 않는다.
#[tokio::test]
async fn automation_turns_carry_no_tool_lines_but_the_owners_reply_does() {
    let Some(x) = world().await else { return };
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let second = x.agent_named("aw-second").await;
    let post = x.automation_post("aw-bot").await;
    x.tool_line(&post, "{}", "").await;
    let l = x.lease(&post).await;
    x.pin(&l, &post).await;
    assert!(x.rules(&x.bot, &post).await.is_empty());

    let given = x
        .call(&x.bot, Some(&post), &x.ch, &post, "aw-second", "report")
        .await;
    x.end(&l).await;
    let l2 = x.lease_of(&second, &given).await;
    x.pin(&l2, &post).await;
    assert!(x.rules(&second, &given).await.is_empty());
    x.report(&second, &given, &x.ch, &post).await;
    x.end(&l2).await;
    // 결말은 넘긴 글로 온다.
    let l = x.lease(&given).await;
    x.pin(&l, &post).await;
    assert!(x.rules(&x.bot, &given).await.is_empty());
    x.end(&l).await;

    let (reply, _, l) = x.started(&x.a, Some(&post)).await;
    assert_eq!(x.rules(&x.bot, &reply).await, [RULE]);
    x.end(&l).await;
    let (reply, _, l) = x.started(&x.b, Some(&post)).await;
    assert!(x.rules(&x.bot, &reply).await.is_empty());
    x.end(&l).await;

    let next = x.automation_post("aw-bot").await;
    let l = x.lease(&next).await;
    x.pin(&l, &post).await;
    assert!(x.rules(&x.bot, &next).await.is_empty());
    x.end(&l).await;
    let (reply, _, _) = x.started(&x.a, Some(&next)).await;
    assert!(x.rules(&x.bot, &reply).await.is_empty());
}

/// 켜면 7일 도구 허가의 「시킨 사람」도 턴의 일에서 읽는다 — 임대에 다른 사람이 적혀 있어도 그렇고, 일이 없으면 모름이다. 요청 줄에 적는
/// 값도 같다.
#[tokio::test]
async fn the_asker_of_tool_grants_comes_from_the_work() {
    use harkroom_server::core::grant_key::{Kind, stamp_request_sql, turn_principal};
    let Some(x) = world().await else { return };
    let (head, _, l) = x.started(&x.a, None).await;
    x.run(
        "update secret_turn_lease set principal_account_id = $2::uuid where id = $1::uuid",
        &[&l, &x.b.0.id],
    )
    .await;
    let asker = async || {
        let read = turn_principal(
            &x.pool,
            Kind::Tool,
            &x.bot.id,
            Some(&head),
            Some(&x.operator),
        )
        .await
        .unwrap();
        let req: String = sqlx::query_scalar(
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at) \
             values ($1::uuid, 'tool', 'Bash(git log:*)', 'r', $2::uuid, gen_random_uuid(), now() + interval '1 hour') returning id::text",
        )
        .bind(&x.bot.id)
        .bind(&x.ch)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        x.run(
            stamp_request_sql(Kind::Tool),
            &[&req, &x.bot.id, &head, &x.operator],
        )
        .await;
        let wrote: Option<String> = sqlx::query_scalar(
            "with gone as (delete from permission_request where id = $1::uuid returning principal_account_id) \
             select principal_account_id::text from gone",
        )
        .bind(&req)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        assert_eq!(read, wrote);
        read
    };
    assert_eq!(asker().await.as_ref(), Some(&x.b.0.id));
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    assert_eq!(asker().await.as_ref(), Some(&x.a.0.id));
    x.run(
        "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
        &[&l],
    )
    .await;
    assert_eq!(asker().await, None);
}

/// 명령 기록(`core/command_look.rs`)의 채널·스레드는 임대에서 읽는다 — 토큰이 틀리거나, 남의 임대거나, 끝난 임대면 없다.
#[tokio::test]
async fn a_command_look_is_placed_by_its_live_lease() {
    use harkroom_server::core::command_look::{parse_body, place};
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    const TOKEN: &str = "aw-look-token";
    let (head, _root, l) = x.started(&x.a, None).await;
    x.run(
        "update secret_turn_lease set token_hash = $2 where id = $1::uuid",
        &[&l, &harkroom_server::auth::hash_token(TOKEN)],
    )
    .await;
    let seen = async |who: &Account, token: &str| {
        let sent = serde_json::json!({
            "leaseId": l, "token": token, "answer": "clear", "why": null, "rules": [], "spared": false, "micros": 1,
        });
        let look = parse_body(Some(&sent)).unwrap();
        place(&x.pool, &who.id, &x.operator, &look).await.unwrap()
    };
    let on = async || seen(&x.bot, TOKEN).await.map(|p| (p.1, p.2));
    let person = Some("person".to_owned());
    assert_eq!(on().await, Some((head.clone(), person)));
    // 일이 안 적힌 임대는 누가 시켰는지 모르는 턴이다.
    x.run(
        "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
        &[&l],
    )
    .await;
    assert_eq!(on().await, Some((head, None)));
    assert_eq!(seen(&x.bot, "wrong").await, None);
    assert_eq!(seen(&second, TOKEN).await, None);
    x.run(
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&l],
    )
    .await;
    assert_eq!(seen(&x.bot, TOKEN).await, None);
}

/// push 기록(299): 일·시킨 사람·뿌리 스레드는 임대에서 읽는다. 같은 사람이 같은 스레드에서 다시 시키면 뿌리 일은 달라도 묶는 열쇠가 같고,
/// 다른 사람이면 다르다. 넘겨받은 에이전트의 push 는 뿌리의 것이고, 일이 없는 턴은 비운 채 적는다.
#[tokio::test]
async fn a_push_is_tied_to_who_asked_and_the_root_thread() {
    use harkroom_server::core::work_push::{Noted, PushBody, note};
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    const TOKEN: &str = "aw-push-token";
    let push = async |who: &Account, lease: &str, token: &str, head: char| {
        x.run(
            "update secret_turn_lease set token_hash = $2 where id = $1::uuid",
            &[lease, &harkroom_server::auth::hash_token(TOKEN)],
        )
        .await;
        let b = PushBody {
            lease_id: lease.into(),
            token: token.into(),
            repo: "O/R".into(),
            branch: "feat/x".into(),
            head_sha: head.to_string().repeat(40),
            remote_at: None,
        };
        note(&x.pool, &who.id, &x.operator, &b).await.unwrap()
    };
    type Row = (Option<String>, Option<String>, Option<String>, String);
    let row = async |lease: &str| -> Row {
        sqlx::query_as(
            "select root_work_id::text, requester_account_id::text, root_thread_id::text, scope from work_push where lease_id = $1::uuid",
        )
        .bind(lease)
        .fetch_one(&x.pool)
        .await
        .unwrap()
    };
    let linked = Noted::New { linked: true };

    let (head, root, l) = x.started(&x.a, None).await;
    assert_eq!(push(&x.bot, &l, "wrong", 'a').await, Noted::LeaseInvalid);
    assert_eq!(push(&second, &l, TOKEN, 'a').await, Noted::LeaseInvalid);
    assert_eq!(push(&x.bot, &l, TOKEN, 'a').await, linked);
    assert_eq!(push(&x.bot, &l, TOKEN, 'a').await, Noted::Already);
    let a = Some(x.a.0.id.clone());
    let scope = "repo:o/r".to_owned();
    assert_eq!(
        row(&l).await,
        (Some(root.clone()), a.clone(), Some(head.clone()), scope)
    );

    // 넘겨받은 에이전트 — 뿌리는 그대로다.
    let given = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "report")
        .await;
    let l2 = x.lease_of(&second, &given).await;
    assert_eq!(push(&second, &l2, TOKEN, 'b').await, linked);
    assert_eq!(row(&l2).await, row(&l).await);
    x.end(&l).await;
    assert_eq!(push(&x.bot, &l, TOKEN, 'c').await, Noted::LeaseInvalid);

    // 같은 사람이 이어서 시킨 것 — 새 뿌리, 같은 열쇠. 다른 사람이면 열쇠가 다르다.
    let (_, again, l3) = x.started(&x.a, Some(&head)).await;
    assert_eq!(push(&x.bot, &l3, TOKEN, 'd').await, linked);
    let r = row(&l3).await;
    assert_ne!(again, root);
    assert_eq!(
        (r.0, r.1, r.2),
        (Some(again), a.clone(), Some(head.clone()))
    );
    x.end(&l3).await;
    let (_, _, l4) = x.started(&x.b, Some(&head)).await;
    assert_eq!(push(&x.bot, &l4, TOKEN, 'e').await, linked);
    assert_eq!(row(&l4).await.1.as_ref(), Some(&x.b.0.id));
    x.end(&l4).await;

    // 일이 없는 턴.
    let (_, _, l5) = x.started(&x.a, None).await;
    x.run(
        "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
        &[&l5],
    )
    .await;
    assert_eq!(
        push(&x.bot, &l5, TOKEN, 'f').await,
        Noted::New { linked: false }
    );
    let r = row(&l5).await;
    assert_eq!((r.0, r.1, r.2), (None, None, None));
}

/// 머지를 「시킨 일」로 본 기록: 같은 사람이 같은 스레드에서 시킨 일이 올린 head 이거나 그 사람이 저장소와 PR 번호를 적었을 때만 허락이고,
/// 포크·모르는 출처·다른 head·다른 사람의 push·없는 위임장·멈춘 일은 닫힌다. 자동화 턴은 표지로 갈린다.
#[tokio::test]
async fn a_merge_is_also_recorded_as_asked_work() {
    use harkroom_server::core::merge_asked_shadow::{AskedFacts, compare};
    let Some(x) = world().await else { return };
    let ask = async |lease: &str, cause: &str, head_ref: Option<&str>, cross: Option<bool>| {
        let f = AskedFacts {
            merge: MergeFacts {
                agent: x.bot.id.clone(),
                channel: Some(x.ch.clone()),
                thread: None,
                lease: lease.into(),
                verdict: "no_mandate_line".into(),
                approval: false,
                used_line: None,
                repo: "O/R".into(),
                pr: Some(7),
                head: Some(HEAD.into()),
                gh_user: None,
            },
            cause: Some(cause.into()),
            head_ref: head_ref.map(str::to_owned),
            cross_repo: cross,
        };
        compare(&x.pool, f).await.detail.unwrap()
    };
    let pushed = async |lease: &str, branch: &str, sha: &str| {
        x.run(
            "insert into work_push(lease_id, agent_account_id, work_id, root_work_id, requester_account_id, root_thread_id, scope, branch, head_sha) \
             select l.id, l.agent_id, k.id, r.id, r.requester_account_id, r.thread_root_id, 'repo:o/r', $2, $3 \
               from secret_turn_lease l join auth_work k on k.id = l.auth_work_id join auth_work r on r.id = k.root_id where l.id = $1::uuid",
            &[lease, branch, sha],
        )
        .await;
    };
    let same = (Some("feat/x"), Some(false));
    let old = "b".repeat(40);

    // A 의 첫 일이 다른 head 를, B 의 일이 이 head 를 올렸다.
    let (head, _, l) = x.started(&x.a, None).await;
    let d = ask(&l, &head, same.0, same.1).await;
    assert_eq!(
        (&d["closed"], &d["branch"]),
        (&json!("not_ours"), &json!("both_deny"))
    );
    assert_eq!(d["branchShared"], false);
    pushed(&l, "feat/x", &old).await;
    x.end(&l).await;
    let (_, _, lb) = x.started(&x.b, Some(&head)).await;
    pushed(&lb, "feat/x", HEAD).await;
    x.end(&lb).await;
    let (m2, r2, l2) = x.started(&x.a, Some(&head)).await;
    let d = ask(&l2, &m2, same.0, same.1).await;
    assert_eq!(
        (&d["closed"], &d["pushed"], &d["pushedElsewhere"]),
        (&json!("other_head"), &json!(false), &json!(true))
    );
    assert_eq!(d["branchShared"], true);
    pushed(&l2, "feat/x", HEAD).await;
    x.end(&l2).await;

    // 이어서 시킨 새 일에서도 허락이다. 브랜치가 다르거나 포크이거나 출처를 모르면 닫는다.
    let (m3, r3, l3) = x.started(&x.a, Some(&head)).await;
    assert_ne!(r2, r3);
    for (head_ref, cross, closed, pushed) in [
        (same.0, same.1, Value::Null, json!(true)),
        (Some("feat/y"), Some(false), json!("not_ours"), json!(false)),
        (same.0, Some(true), json!("fork"), json!(true)),
        (None, None, json!("source_unknown"), Value::Null),
    ] {
        let d = ask(&l3, &m3, head_ref, cross).await;
        assert_eq!((&d["closed"], &d["pushed"]), (&closed, &pushed), "{d}");
        assert_eq!(d["named"], false);
        assert!(!d.to_string().to_lowercase().contains("o/r"), "{d}");
    }
    let d = ask(&l3, &m3, same.0, same.1).await;
    assert_eq!(
        (&d["branch"], &d["automation"]),
        (&json!("new_only"), &json!(false))
    );

    // 위임장이 7일 쉬었거나 끝났으면 닫지만, 올린 것은 그대로 적는다. 멈춘 일도 닫는다.
    let idle = "update mandate set last_activity_at = now() - interval '8 days', created_at = now() - interval '9 days' \
                where root_message_id = $1::uuid and ended_at is null";
    let active = "update mandate set last_activity_at = now() where root_message_id = $1::uuid and ended_at is null";
    x.run(idle, &[&head]).await;
    let d = ask(&l3, &m3, same.0, same.1).await;
    assert_eq!(
        (&d["closed"], &d["pushed"]),
        (&json!("mandate_idle"), &json!(true))
    );
    x.run(active, &[&head]).await;
    assert_eq!(ask(&l3, &m3, same.0, same.1).await["closed"], Value::Null);
    x.run("update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid", &[&r3, &x.a.0.id]).await;
    assert_eq!(ask(&l3, &m3, same.0, same.1).await["closed"], "canceled");
    x.end(&l3).await;

    // 저장소와 PR 번호를 적은 글 — 다른 사람이 적었거나, 나중에 고친 글이면 치지 않는다.
    let (h2, _, l4) = x.started(&x.a, None).await;
    x.end(&l4).await;
    x.say(&x.b, Some(&h2), "@aw-bot o/r#7 merge").await;
    let (m5, _, l5) = x.started(&x.a, Some(&h2)).await;
    assert_eq!(
        ask(&l5, &m5, Some("z"), Some(false)).await["closed"],
        "not_ours"
    );
    let named = x.say(&x.a, Some(&h2), "@aw-bot o/r#7 merge").await;
    let d = ask(&l5, &m5, Some("z"), Some(false)).await;
    assert_eq!((&d["closed"], &d["named"]), (&Value::Null, &json!(true)));
    assert_eq!(ask(&l5, &m5, Some("z"), Some(true)).await["closed"], "fork");
    x.run(
        "update message set edited_at = now() where id = $1::uuid",
        &[&named],
    )
    .await;
    assert_eq!(
        ask(&l5, &m5, Some("z"), Some(false)).await["closed"],
        "not_ours"
    );

    // 일이 없는 자동화 턴.
    x.run("update message set meta = jsonb_build_object('automation', '{}'::jsonb) where id = $1::uuid", &[&m5]).await;
    x.run(
        "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
        &[&l5],
    )
    .await;
    let d = ask(&l5, &m5, same.0, same.1).await;
    assert_eq!(
        (&d["closed"], &d["automation"]),
        (&json!("no_work"), &json!(true))
    );

    // 계획 단계 카드의 답으로 깬 턴은 근거로 치지 않는다 — 그 턴의 머지도, 그 턴이 올린 head 를 본 다른 턴의 머지도.
    let step = async |cause: &str, origin: &str| {
        x.run(
            "update wake set origin = $2 where message_id = $1::uuid and state <> 'canceled'",
            &[cause, origin],
        )
        .await;
    };
    let (h3, _, l5) = x.started(&x.a, None).await;
    pushed(&l5, "feat/step", HEAD).await;
    let at = (Some("feat/step"), Some(false));
    assert_eq!(ask(&l5, &h3, at.0, at.1).await["closed"], Value::Null);
    step(&h3, "ask_step").await;
    let d = ask(&l5, &h3, at.0, at.1).await;
    assert_eq!(
        (&d["closed"], &d["pushed"], &d["pushedElsewhere"]),
        (&json!("step_answer"), &json!(false), &json!(false))
    );
    x.end(&l5).await;
    let (m6, _, l6) = x.started(&x.a, Some(&h3)).await;
    assert_eq!(ask(&l6, &m6, at.0, at.1).await["closed"], "not_ours");
    let state = async |to: &str| {
        x.run(
            "update wake set state = $2 where message_id = $1::uuid and origin = 'ask_step'",
            &[&h3, to],
        )
        .await;
    };
    state("canceled").await;
    assert_eq!(ask(&l6, &m6, at.0, at.1).await["closed"], "not_ours");
    state("delivered").await;
    step(&h3, "human_post").await;
    assert_eq!(ask(&l6, &m6, at.0, at.1).await["closed"], Value::Null);
}

/// 시킨 일의 머지를 줄 없이 보는 판정의 도우미.
impl World {
    /// 그 임대의 push 한 줄 — GitHub 의 시각은 임대가 선 때에서 `after` 초 뒤(비우면 모름).
    async fn pushed_at(&self, lease: &str, branch: &str, sha: &str, after: Option<i32>) {
        let after = after.map(|a| a.to_string()).unwrap_or_default();
        self.run(
            "insert into work_push(lease_id, agent_account_id, work_id, root_work_id, requester_account_id, root_thread_id, scope, branch, head_sha, pushed_at, remote_at) \
             select l.id, l.agent_id, k.id, r.id, r.requester_account_id, r.thread_root_id, 'repo:o/r', $2, $3, clock_timestamp(), \
                    l.created_at + make_interval(secs => nullif($4, '')::int) \
               from secret_turn_lease l left join auth_work k on k.id = l.auth_work_id left join auth_work r on r.id = k.root_id where l.id = $1::uuid",
            &[lease, branch, sha, &after],
        )
        .await;
    }

    async fn origin(&self, cause: &str, origin: &str) {
        self.run(
            "update wake set origin = $2 where message_id = $1::uuid and state <> 'canceled'",
            &[cause, origin],
        )
        .await;
    }

    /// 비공개 저장소의 `branch` 에서 온 PR 로 판정한다 — 허락이면 근거, 아니면 닫은 까닭.
    async fn asked(&self, who: &Account, lease: &str, branch: &str) -> String {
        self.asked_as(who, lease, |a| a.head_ref = Some(branch))
            .await
    }

    async fn asked_as<'a>(
        &self,
        who: &'a Account,
        lease: &'a str,
        set: impl FnOnce(&mut harkroom_server::core::merge_asked_judge::Ask<'a>),
    ) -> String {
        use harkroom_server::core::{mandate_line_match::MergeAction, merge_asked_judge as j};
        const ACTION: MergeAction<'static> = MergeAction {
            repo: "O/R",
            pr: Some(7),
            head: Some(HEAD),
            gh_user: Some("bot"),
            ci_override: false,
        };
        let mut ask = j::Ask {
            agent: &who.id,
            lease,
            action: &ACTION,
            head_ref: Some("feat/x"),
            cross_repo: Some(false),
            private: Some(true),
            base_ref: Some("main"),
        };
        set(&mut ask);
        let gates = harkroom_server::core::review_verdict::Gates::parse(Some(&format!(
            "security={},{}",
            self.b.0.id, self.bot.id
        )));
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let got = j::judge(
            &self.pool,
            &ask,
            std::slice::from_ref(&self.a.0.id),
            &gates,
            now,
        )
        .await;
        match got.closed {
            Some(c) => c.into(),
            None => got.via.unwrap().into(),
        }
    }
}

/// 켜도 줄로 통과하던 머지는 그대로이고, 줄이 없어 닫히던 것만 이어서 본다. 다른 소유자의 일과 다른 까닭으로 닫힌 것은 그대로 닫힌다.
#[tokio::test]
async fn asked_work_opens_only_what_had_no_line() {
    use harkroom_server::core::{merge_asked_judge, merge_checks, merge_work_judge};
    let Some(x) = world().await else { return };
    merge_work_judge::enable(x.pool.clone());
    let facts = async |lease: &str, branch: &str| {
        x.merges(&x.bot, lease).await;
        let o = json!({ "leaseId": lease, "token": "aw-lease-token", "repo": "o/r", "number": 7, "headSha": HEAD,
            "headRef": branch, "crossRepo": false, "private": true, "baseRef": "main" });
        let r = merge_checks::decide_with_all_pools(&x.pool, &x.bot.id, &x.operator, &o)
            .await
            .unwrap()
            .expect("not answered");
        let s = r.status().as_u16();
        let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (s, serde_json::from_slice::<Value>(&b).unwrap())
    };
    let (head, work, l) = x.started(&x.a, None).await;
    x.pushed_at(&l, "feat/x", HEAD, Some(1)).await;
    assert_eq!(facts(&l, "feat/x").await.0, 403, "off");
    x.open_line(&head, "{}", "button").await;
    let (s, off) = facts(&l, "feat/x").await;
    assert_eq!(s, 200);

    merge_asked_judge::enable(vec![x.a.0.id.clone()]);
    let (s, on) = facts(&l, "feat/x").await;
    assert_eq!((s, &on), (200, &off), "the line still decides");
    assert!(on["mandateLine"].is_object() && on.get("viaAsked").is_none());
    x.run("delete from mandate_line", &[]).await;

    let (s, b) = facts(&l, "feat/x").await;
    assert_eq!((s, &b["viaAsked"]), (200, &json!("pushed")), "{b}");
    assert_eq!(b["grantedBy"], json!(x.a.0.id));
    assert_eq!(facts(&l, "feat/y").await.0, 403);
    // 오퍼레이터가 PR 의 사실을 싣지 않으면 닫는다.
    let (s, d) = x.merges(&x.bot, &l).await;
    assert_eq!(
        (s, &d["work"]["closed"], &d["work"]["asked"]["closed"]),
        (403, &json!("no_line"), &json!("source_unknown")),
        "{d}"
    );
    x.run("update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid", &[&work, &x.a.0.id]).await;
    assert_eq!(facts(&l, "feat/x").await.0, 403);
    x.end(&l).await;

    // B 가 시킨 일 — 소유자가 시킨 것이 아니다.
    let (_, _, lb) = x.started(&x.b, None).await;
    x.pushed_at(&lb, "feat/b", HEAD, Some(1)).await;
    assert_eq!(facts(&lb, "feat/b").await.0, 403);
}

/// 올린 head 가 근거가 되는 때: 저장소·브랜치·head 와 묶음이 같고, GitHub 의 시각이 그 턴 뒤이고, 다른 묶음이 먼저 적지 않았고, 올린 일이 살아 있다.
#[tokio::test]
async fn a_pushed_head_counts_only_for_the_turn_that_pushed_it() {
    let Some(x) = world().await else { return };
    let (head, w1, l1) = x.started(&x.a, None).await;
    for (branch, after) in [("early", Some(-5)), ("unknown", None)] {
        x.pushed_at(&l1, branch, HEAD, after).await;
        assert_eq!(x.asked(&x.bot, &l1, branch).await, "not_ours", "{branch}");
    }
    // 시각 없이 적힌 뒤 시각이 실려 오면 그때부터 근거다.
    x.pushed_at(&l1, "unknown", HEAD, Some(1)).await;
    assert_eq!(x.asked(&x.bot, &l1, "unknown").await, "pushed");
    x.pushed_at(&l1, "old", &"b".repeat(40), Some(1)).await;
    assert_eq!(x.asked(&x.bot, &l1, "old").await, "not_ours");
    x.pushed_at(&l1, "ours", HEAD, Some(1)).await;
    x.pushed_at(&l1, "late", HEAD, Some(1)).await;
    for (cross, want) in [(Some(true), "fork"), (None, "source_unknown")] {
        let got = x
            .asked_as(&x.bot, &l1, |a| {
                a.head_ref = Some("ours");
                a.cross_repo = cross;
            })
            .await;
        assert_eq!(got, want);
    }
    x.end(&l1).await;

    // 다른 사람의 일이 먼저 적었으면 닫고, 나중에 적었으면 그대로다.
    let (_, _, lb) = x.started(&x.b, Some(&head)).await;
    x.pushed_at(&lb, "theirs", HEAD, Some(1)).await;
    x.pushed_at(&lb, "late", HEAD, Some(1)).await;
    x.end(&lb).await;
    let (m2, _, l2) = x.started(&x.a, Some(&head)).await;
    x.pushed_at(&l2, "theirs", HEAD, Some(1)).await;
    assert_eq!(x.asked(&x.bot, &l2, "theirs").await, "pushed_elsewhere");
    for branch in ["ours", "late"] {
        assert_eq!(x.asked(&x.bot, &l2, branch).await, "pushed", "{branch}");
    }
    // 올린 일이 멈췄으면 세지 않는다.
    x.run("update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid", &[&w1, &x.a.0.id]).await;
    assert_eq!(x.asked(&x.bot, &l2, "ours").await, "push_canceled");

    // 거둔 줄, 다른 계정을 정한 줄, 쉰 위임장.
    x.pushed_at(&l2, "now", HEAD, Some(1)).await;
    assert_eq!(x.asked(&x.bot, &l2, "now").await, "pushed");
    let line = x.open_line(&head, r#"{"ghUser":"other"}"#, "button").await;
    assert_eq!(x.asked(&x.bot, &l2, "now").await, "gh_user");
    x.run(
        "update mandate_line set revoked_at = now() where id = $1::uuid",
        &[&line],
    )
    .await;
    assert_eq!(x.asked(&x.bot, &l2, "now").await, "line_revoked");
    x.run("delete from mandate_line", &[]).await;
    x.run(
        "update mandate set last_activity_at = now() - interval '8 days', created_at = now() - interval '9 days' \
          where root_message_id = $1::uuid and ended_at is null",
        &[&head],
    )
    .await;
    assert_eq!(x.asked(&x.bot, &l2, "now").await, "mandate_idle");
    x.run(
        "update mandate set last_activity_at = now() where root_message_id = $1::uuid and ended_at is null",
        &[&head],
    )
    .await;

    // 하지 말라는 말은 올린 것도 막는다.
    x.say(&x.a, Some(&head), "@aw-bot 머지는 하지 마").await;
    assert_eq!(x.asked(&x.bot, &l2, "now").await, "told_not");
    assert_eq!(x.work(&m2, &x.bot.id).await.unwrap().1, x.a.0.id);
}

/// 계획 단계 카드의 답으로 깬 턴과 거기서 예약·위임으로 이어진 턴은 근거가 아니다. 그 앞에 돈 턴과 사람이 새로 시킨 턴은 근거다.
#[tokio::test]
async fn what_follows_a_step_answer_does_not_count() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, w1, l1) = x.started(&x.a, None).await;
    x.pushed_at(&l1, "before", HEAD, Some(1)).await;
    x.end(&l1).await;
    let same_work = async |origin: &str| {
        let (m, _, l) = x.started(&x.a, Some(&head)).await;
        x.origin(&m, origin).await;
        x.run(
            "update secret_turn_lease set auth_work_id = $2::uuid where id = $1::uuid",
            &[&l, &w1],
        )
        .await;
        (m, l)
    };
    let (m2, l2) = same_work("ask_step").await;
    x.pushed_at(&l2, "answer", HEAD, Some(1)).await;
    assert_eq!(x.asked(&x.bot, &l2, "answer").await, "step_answer");
    let given = x
        .call(&x.bot, Some(&m2), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l2).await;
    let ls = x.lease_of(&second, &given).await;
    x.pushed_at(&ls, "given", HEAD, Some(1)).await;
    assert_eq!(x.asked(&second, &ls, "given").await, "step_answer");
    x.end(&ls).await;
    let (_, l3) = same_work("scheduled").await;
    x.pushed_at(&l3, "later", HEAD, Some(1)).await;
    assert_eq!(x.asked(&x.bot, &l3, "later").await, "step_answer");
    x.end(&l3).await;

    let (_, _, l4) = x.started(&x.a, Some(&head)).await;
    for (branch, want) in [
        ("before", "pushed"),
        ("answer", "push_step_answer"),
        ("given", "push_step_answer"),
        ("later", "push_step_answer"),
    ] {
        assert_eq!(x.asked(&x.bot, &l4, branch).await, want, "{branch}");
    }
}

/// 콕 집은 글이 근거가 되는 때: 시킨 사람이 하루 안에 쓰고 고치지 않은 글이고, 브랜치를 다른 묶음과 나눠 쓰지 않고, 이어 부른 턴이 아니다.
#[tokio::test]
async fn a_named_merge_counts_only_from_a_fresh_untouched_post() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, l0) = x.started(&x.a, None).await;
    x.end(&l0).await;
    x.say(&x.b, Some(&head), "@aw-bot o/r#7 머지해").await;
    let m = x.say(&x.a, Some(&head), "@aw-bot #7 머지해").await;
    let l = x.lease(&m).await;
    assert_eq!(x.asked(&x.bot, &l, "z").await, "not_ours");
    let named = x.say(&x.a, Some(&head), "@aw-bot o/r#7 머지해").await;
    assert_eq!(x.asked(&x.bot, &l, "z").await, "named");
    assert_eq!(
        x.asked_as(&x.bot, &l, |a| a.cross_repo = Some(true)).await,
        "fork"
    );

    for (off, on) in [
        (
            "update message set edited_at = now() + interval '1 second' where id = $1::uuid",
            "update message set edited_at = null where id = $1::uuid",
        ),
        (
            "update auth_work set created_at = created_at - interval '25 hours' where source_message_id = $1::uuid",
            "update auth_work set created_at = created_at + interval '25 hours' where source_message_id = $1::uuid",
        ),
        (
            "update wake set origin = 'plan_start' where message_id = $1::uuid",
            "update wake set origin = 'human_reply' where message_id = $1::uuid",
        ),
    ] {
        x.run(off, &[&named]).await;
        assert_eq!(x.asked(&x.bot, &l, "z").await, "not_ours", "{off}");
        x.run(on, &[&named]).await;
        assert_eq!(x.asked(&x.bot, &l, "z").await, "named", "{on}");
    }

    // 넘겨받은 에이전트도 같은 글을 쓴다.
    let given = x
        .call(&x.bot, Some(&m), &x.ch, &head, "aw-second", "report")
        .await;
    let ls = x.lease_of(&second, &given).await;
    assert_eq!(x.asked(&second, &ls, "z").await, "named");

    for origin in ["objective_loop", "agent_call"] {
        x.origin(&m, origin).await;
        assert_eq!(x.asked(&x.bot, &l, "z").await, "resumed", "{origin}");
    }
    // 목적 다시 알림으로 이은 턴은, 시킨 뒤에 끝난 위임장이 있으면 통째로 닫는다.
    x.origin(&m, "objective_loop").await;
    x.pushed_at(&l, "mine", HEAD, Some(1)).await;
    assert_eq!(x.asked(&x.bot, &l, "mine").await, "pushed");
    x.run(
        "insert into mandate (owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id, ended_at) \
         select owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id, now() \
           from mandate where root_message_id = $1::uuid and ended_at is null",
        &[&head],
    )
    .await;
    assert_ne!(x.asked(&x.bot, &l, "mine").await, "pushed");
    x.run("delete from mandate where ended_at is not null", &[])
        .await;
    x.origin(&m, "human_reply").await;

    x.run(
        "insert into work_push(lease_id, agent_account_id, scope, branch, head_sha) select id, agent_id, 'repo:o/r', 'z', $2 from secret_turn_lease where id = $1::uuid",
        &[&l0, &"c".repeat(40)],
    )
    .await;
    assert_eq!(x.asked(&x.bot, &l, "z").await, "branch_shared");
}

/// 공개이거나 비공개인지 모르는 저장소는, 이 head·이 대상 브랜치의 살아 있는 OK 기록이 있어야 한다. 머지하는 에이전트 자신의 기록은 세지 않는다.
#[tokio::test]
async fn a_public_repo_needs_the_review_of_this_head() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (_, _, l) = x.started(&x.a, None).await;
    x.pushed_at(&l, "feat/x", HEAD, Some(1)).await;
    let record = async |who: &str, head: &str, base: &str, verdict: &str| {
        x.run(
            "insert into review_verdict(repo, pr_number, head_sha, base_ref, base_sha, gate, verdict, reviewer_id, created_at) \
             values ('o/r', 7, $2, $3, $2, 'security', $4, $1::uuid, clock_timestamp())",
            &[who, head, base, verdict],
        )
        .await;
    };
    let old = "d".repeat(40);
    let b = x.b.0.id.as_str();
    for (who, head, base, verdict, want) in [
        ("", "", "", "", "no_review"),
        (b, old.as_str(), "main", "ok", "no_review"),
        (b, HEAD, "dev", "ok", "no_review"),
        (x.bot.id.as_str(), HEAD, "main", "ok", "no_review"),
        (second.id.as_str(), HEAD, "main", "ok", "no_review"),
        (b, HEAD, "main", "ok", "pushed"),
        (b, HEAD, "main", "block", "no_review"),
    ] {
        if !who.is_empty() {
            record(who, head, base, verdict).await;
        }
        for private in [Some(false), None] {
            let got = x.asked_as(&x.bot, &l, |a| a.private = private).await;
            assert_eq!(got, want, "{base} {verdict} {private:?}");
        }
        assert_eq!(x.asked(&x.bot, &l, "feat/x").await, "pushed");
    }
}

/// 채널 도구 허가(`tool.allow`)를 어느 턴에 싣는지 볼 때의 도우미.
impl World {
    /// A 가 이 채널에서 `who` 에게 준, 7일 남은 허가.
    async fn channel_grant(&self, who: &Account) {
        self.run(
            "insert into account_grant(account_id, capability, scope, granted_by, expires_at, allow_agent_cause) \
             values ($1::uuid, 'tool.allow', $2, $3::uuid, now() + interval '7 days', false)",
            &[&who.id, &format!("tool:{}:{RULE}", self.ch), &self.a.0.id],
        )
        .await;
    }

    /// `cause` 로 도는 `who` 의 턴에 채널 허가가 실리나. 모든 채널의 합(`reach`)에는 늘 있다.
    async fn granted(&self, who: &Account, cause: &str) -> bool {
        let v = self.allows(who, cause, &self.ch).await;
        assert_eq!(v["reach"], json!([RULE]));
        v["rules"] == json!([RULE])
    }

    /// `who` 가 `cause` 로 도는 턴에서 예약을 걸고, 그 예약이 울린다 — 울린 줄.
    async fn woken_later(&self, who: &Account, cause: &str, root: &str) -> String {
        let args = json!({ "channelId": self.ch, "threadRootId": root, "notBeforeSec": 60, "reason": "later" });
        let out = harkroom_server::core::mcp::turn_wake::answer(
            &self.st,
            who,
            &args,
            Some(cause),
            None,
            true,
        )
        .await
        .expect("no reservation");
        assert!(!out.contains("isError\":true"), "{out}");
        self.ring(who).await
    }

    /// `who` 에게 걸린 예약을 지금 울린다 — 울린 줄.
    async fn ring(&self, who: &Account) -> String {
        let line: String = sqlx::query_scalar(
            "update agent_wake set wake_at = now() - interval '1 second' \
              where account_id = $1::uuid and fired_at is null and canceled_at is null returning message_id::text",
        )
        .bind(&who.id)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        harkroom_server::loops::wake::sweep(&self.pool)
            .await
            .unwrap();
        line
    }

    /// `cause` 로 깬 `bot` 의 턴과 거기서 이어지는 턴들에 채널 허가가 실리나 — (이름, 실렸나).
    async fn along(&self, second: &Account, cause: &str, root: &str) -> Vec<(&'static str, bool)> {
        let bot = &self.bot;
        let mut got = vec![];
        let l = self.lease(cause).await;
        got.push(("called", self.granted(bot, cause).await));
        let given = self
            .call(bot, Some(cause), &self.ch, root, "aw-second", "report")
            .await;
        let line = self.woken_later(bot, cause, root).await;
        let card = self.ask(root, cause).await;
        let watch = self.watch(bot, 1, root, Some(&l)).await;
        self.end(&l).await;
        self.merged(bot, &watch).await;
        let news: String = sqlx::query_scalar(
            "select message_id::text from wake where account_id = $1::uuid and origin = 'pr_watch' order by created_at desc limit 1",
        )
        .bind(&bot.id)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let l = self.lease(&news).await;
        got.push(("watched", self.granted(bot, &news).await));
        self.end(&l).await;

        let l = self.lease_of(second, &given).await;
        got.push(("delegated", self.granted(second, &given).await));
        self.report(second, &given, &self.ch, root).await;
        self.end(&l).await;
        let l = self.lease(&given).await;
        got.push(("reported", self.granted(bot, &given).await));
        self.end(&l).await;

        let l = self.lease(&line).await;
        got.push(("scheduled", self.granted(bot, &line).await));
        // 예약으로 깬 턴이 다시 넘긴 일.
        let again = self
            .call(bot, Some(&line), &self.ch, root, "aw-second", "report")
            .await;
        self.end(&l).await;
        let l = self.lease_of(second, &again).await;
        got.push(("delegated later", self.granted(second, &again).await));
        // 사용 한도로 멈췄다가 다시 깬다.
        assert!(self.stalled(second, root, &again).await);
        self.end(&l).await;
        let wait = self.ring(second).await;
        let l = self.lease_of(second, &wait).await;
        got.push(("waited", self.granted(second, &wait).await));
        self.end(&l).await;

        self.answer(&card, &self.a.0.id).await;
        let l = self.lease(&card).await;
        got.push(("answered", self.granted(bot, &card).await));
        self.end(&l).await;
        got
    }
}

/// 켜면 채널 도구 허가는 사람에게서 이어진 턴에만 실린다. 자동화 글로 깬 턴과 거기서 이어진 턴(넘긴 일·보고·한도 대기·예약·카드 답)에는
/// 이미 살아 있는 허가도 실리지 않고, 같은 스레드에 소유자가 쓴 답글에는 실린다.
#[tokio::test]
async fn channel_grants_reach_only_turns_that_began_with_a_person() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    harkroom_server::core::principal_shadow::enable_watch();
    let second = x.agent_named("aw-second").await;
    x.channel_grant(&x.bot).await;
    x.channel_grant(&second).await;

    // 켜기 전에는 가르지 않는다.
    let post = x.automation_post("aw-bot").await;
    let got = x.along(&second, &post, &post).await;
    assert!(got.iter().all(|(_, on)| *on), "{got:?}");

    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let post = x.automation_post("aw-bot").await;
    let got = x.along(&second, &post, &post).await;
    assert!(got.iter().all(|(_, on)| !*on), "{got:?}");
    let (reply, _, l) = x.started(&x.a, Some(&post)).await;
    assert!(x.granted(&x.bot, &reply).await);
    x.end(&l).await;

    // 자동화가 깨운 턴이 사람의 스레드에 넘긴 일에도 실리지 않는다.
    let head = x.say(&x.a, None, "a person's thread").await;
    let post = x.automation_post("aw-bot").await;
    let l = x.lease(&post).await;
    let given = x
        .call(&x.bot, Some(&post), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    let l = x.lease_of(&second, &given).await;
    assert!(!x.granted(&second, &given).await);
    x.end(&l).await;

    // 사람이 시킨 일은 이어진 턴까지 모두, 그리고 같은 채널의 다른 스레드에서도 그대로다.
    for _ in 0..2 {
        let head = x.say(&x.a, None, "@aw-bot go").await;
        let got = x.along(&second, &head, &head).await;
        assert!(got.iter().all(|(_, on)| *on), "{got:?}");
    }
}

/// 일이 비어도 임대에 시킨 사람이 적혀 있으면 실린다. 둘 다 없거나, 턴을 모르거나, 임대가 끝났으면 싣지 않는다. 스위치에 따라 뜻이 다른
/// `principal_account_id` 는 보지 않는다.
#[tokio::test]
async fn a_turn_without_work_needs_a_recorded_asker() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    x.channel_grant(&x.bot).await;
    let (head, _, l) = x.started(&x.a, None).await;
    x.run(
        "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
        &[&l],
    )
    .await;
    assert!(x.granted(&x.bot, &head).await);
    x.run(
        "update secret_turn_lease set shadow_principal_id = null, principal_account_id = $2::uuid where id = $1::uuid",
        &[&l, &x.a.0.id],
    )
    .await;
    assert!(!x.granted(&x.bot, &head).await);
    let (next, _, l) = x.started(&x.a, None).await;
    assert!(x.granted(&x.bot, &next).await);
    x.end(&l).await;
    assert!(!x.granted(&x.bot, &next).await);
}

/// `permission.request` 의 「이미 허가됨」은 그 턴에 실리는 허가일 때만이다 — 실리지 않는 턴에는 카드가 선다.
#[tokio::test]
async fn an_unused_channel_grant_is_not_answered_as_already_granted() {
    use harkroom_server::core::mcp::permission_request::accept;
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.channel_grant(&x.bot).await;
    let ask = async |cause: &str, root: &str| {
        let args = json!({ "channelId": x.ch, "threadRootId": root, "kind": "tool", "rule": RULE, "reason": "r" });
        let out = accept(
            &x.pool,
            Some(&x.st),
            &x.bot,
            &args,
            (Some(cause), None, Some(&x.operator)),
            &harkroom_server::core::permission_command::Header::Absent,
            None,
        )
        .await
        .expect("no answer");
        out.contains("alreadyGranted")
    };
    let post = x.automation_post("aw-bot").await;
    let l = x.lease(&post).await;
    assert!(ask(&post, &post).await);
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    assert!(!ask(&post, &post).await);
    x.end(&l).await;
    let (head, _, _) = x.started(&x.a, None).await;
    assert!(ask(&head, &head).await);
}

/// 「이번 턴만」 카드를 세우고 답할 때의 도우미.
impl World {
    /// 카드 답을 받는 서버 — 답하면 카드를 세운 에이전트가 깬다.
    async fn ask_base(&self) -> String {
        use harkroom_server::core::ask;
        let p = || self.pool.clone();
        let r = ask::routes(
            ask::AskState {
                read: p(),
                write: p(),
                deny: Some(p()),
                approve: Some(p()),
                owner_notice: Some(PostState {
                    read: p(),
                    write: p(),
                    implicit_ok: true,
                }),
            },
            harkroom_server::auth::AuthPools {
                read: p(),
                write: Some(p()),
            },
            std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        format!("http://{}", common::serve(r.router).await)
    }

    /// 원인 글 `cause` 로 도는 `bot` 의 턴이 `root` 스레드에 세운 도구 카드 — (카드, 요청).
    async fn tool_card(&self, cause: &str, root: &str) -> (String, String) {
        let args = json!({ "channelId": self.ch, "threadRootId": root, "kind": "tool", "rule": RULE, "reason": "r" });
        let out = harkroom_server::core::mcp::permission_request::accept(
            &self.pool,
            Some(&self.st),
            &self.bot,
            &args,
            (Some(cause), None, Some(&self.operator)),
            &harkroom_server::core::permission_command::Header::Absent,
            None,
        )
        .await
        .expect("no answer");
        sqlx::query_as(
            "select card_message_id::text, id::text from permission_request \
              where agent_id = $1::uuid and status = 'pending' and card_message_id is not null order by created_at desc limit 1",
        )
        .bind(&self.bot.id)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("no card: {out}"))
    }

    /// `who` 가 카드에서 「이번 턴만」을 누른다.
    async fn this_turn_only(&self, base: &str, who: &(Account, String), card: &str) {
        let h = [
            ("authorization", who.1.as_str()),
            ("content-type", "application/json"),
        ];
        let (s, _, b) = common::send(
            base,
            axum::http::Method::POST,
            &format!("/channels/{}/messages/{card}/ask-answer", self.ch),
            &h,
            r#"{"optionId":"approve_turn"}"#,
        )
        .await;
        assert!(s.is_success(), "{s} {b}");
    }

    /// 자동화 회차가 세운 카드에 A 가 「이번 턴만」을 눌러 깬 턴 — (회차 글, 카드, 요청, 임대).
    async fn answered_run(&self, base: &str) -> (String, String, String, String) {
        let post = self.automation_post("aw-bot").await;
        let l = self.lease(&post).await;
        let (card, req) = self.tool_card(&post, &post).await;
        self.end(&l).await;
        self.this_turn_only(base, &self.a, &card).await;
        let l = self.lease(&card).await;
        (post, card, req, l)
    }
}

/// 일이 없는 턴이 세운 카드에 「이번 턴만」으로 답하면 그 답으로 깬 턴에 그 줄 하나가 실린다. 같은 위임장의 다른 줄, 그 턴이 넘긴 일,
/// 그 턴이 건 예약, 다른 에이전트에는 실리지 않는다.
#[tokio::test]
async fn this_turn_only_reaches_the_turn_its_card_woke() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    let base = x.ask_base().await;
    let second = x.agent_named("aw-second").await;
    for on in [false, true] {
        if on {
            harkroom_server::core::tool_work_judge::enable(x.pool.clone());
        }
        let (post, card, _, l) = x.answered_run(&base).await;
        assert_eq!(x.rules(&x.bot, &card).await, [RULE], "on={on}");
        if !on {
            x.end(&l).await;
            continue;
        }
        // 켠 뒤에는 그 요청의 줄만이다 — 요청에서 나오지 않은 줄은 같은 턴에 묶여 있어도 아니다.
        let limits = format!(r#"{{"turnCause":"{card}","until":"2999-01-01T00:00:00.000Z"}}"#);
        for (limits, only) in [("{}", ""), (limits.as_str(), x.bot.id.as_str())] {
            let line = x.tool_line(&post, limits, only).await;
            x.run(
                "update mandate_line set scope = 'Bash(git log:*)' where id = $1::uuid",
                &[&line],
            )
            .await;
        }
        assert_eq!(x.rules(&x.bot, &card).await, [RULE]);

        // 그 턴이 넘긴 일과 건 예약.
        let given = x
            .call(&x.bot, Some(&card), &x.ch, &post, "aw-second", "report")
            .await;
        let line = x.woken_later(&x.bot, &card, &post).await;
        let l2 = x.lease_of(&second, &given).await;
        x.pin(&l2, &post).await;
        assert!(x.rules(&second, &given).await.is_empty());
        x.end(&l2).await;

        // 같은 카드의 답으로 깬 다른 에이전트.
        x.run(
            "insert into inbox (account_id, message_id, reason) values ($1::uuid, $2::uuid, 'ask_answered')",
            &[&second.id, &card],
        )
        .await;
        x.run(
            "insert into wake (account_id, message_id, reason, origin) \
             select $1::uuid, message_id, reason, origin from wake where message_id = $2::uuid and account_id = $3::uuid \
             on conflict do nothing",
            &[&second.id, &card, &x.bot.id],
        )
        .await;
        let l2 = x.lease_of(&second, &card).await;
        x.pin(&l2, &post).await;
        assert!(x.rules(&second, &card).await.is_empty());
        x.end(&l2).await;
        assert_eq!(x.rules(&x.bot, &card).await, [RULE]);
        x.end(&l).await;
        assert!(x.rules(&x.bot, &card).await.is_empty());

        let l = x.lease(&line).await;
        x.pin(&l, &post).await;
        assert!(x.rules(&x.bot, &line).await.is_empty());
        x.end(&l).await;

        // 다음 회차.
        let next = x.automation_post("aw-bot").await;
        let l = x.lease(&next).await;
        x.pin(&l, &post).await;
        assert!(x.rules(&x.bot, &next).await.is_empty());
        x.end(&l).await;
    }
}

/// 켜면 사람에게서 이어지지 않은 턴의 도구 카드에는 [이번 턴만]만 서고, 위임장이 없으면 카드 대신 정확한 명령으로 청하라고 답한다. 켜기 전에
/// 선 카드와 사람이 시킨 일의 카드는 그대로다.
#[tokio::test]
async fn a_tool_card_offers_only_what_reaches_the_turn() {
    use harkroom_server::core::mcp::permission_request::accept;
    use harkroom_server::core::permission_command::{Digest, Header};
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    let base = x.ask_base().await;
    let files = Header::Digests(vec![Digest {
        path: "/tmp/k".into(),
        sha256: "0".repeat(64),
        size: 1,
        preview: None,
    }]);
    let ask = async |cause: &str, kind: &str, key: &str, what: &str| {
        let mut args =
            json!({ "channelId": x.ch, "threadRootId": cause, "kind": kind, "reason": "r" });
        args[key] = json!(what);
        accept(
            &x.pool,
            Some(&x.st),
            &x.bot,
            &args,
            (Some(cause), None, Some(&x.operator)),
            &files,
            None,
        )
        .await
        .expect("no answer")
    };
    let requests = "select count(*) from permission_request";
    let all = ["approve_mandate", "approve_turn", "deny"];

    // 켜기 전에 선 카드.
    let old = x.automation_post("aw-bot").await;
    let old_lease = x.lease(&old).await;
    let (old_card, _) = x.tool_card(&old, &old).await;
    assert_eq!(options(&x.meta(&old_card).await), all);

    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let n = x.count(requests).await;
    assert!(ask(&old, "tool", "rule", RULE).await.contains(&old_card));
    assert_eq!(x.count(requests).await, n);
    assert_eq!(options(&x.meta(&old_card).await), all);
    x.end(&old_lease).await;

    // 위임장이 있는 카드 — 남은 단추를 누르면 그 답으로 깬 턴에 실린다.
    let post = x.automation_post("aw-bot").await;
    let l = x.lease(&post).await;
    let (card, _) = x.tool_card(&post, &post).await;
    let m = x.meta(&card).await;
    assert_eq!(options(&m), ["approve_turn", "deny"]);
    assert_eq!(m["ask"]["options"][0]["recommended"], json!(true));
    assert_eq!(
        m["permissionRequest"]["line"]["limits"],
        json!({ "approve_turn": { "turn": true } })
    );
    x.end(&l).await;
    x.this_turn_only(&base, &x.a, &card).await;
    let l = x.lease(&card).await;
    assert_eq!(x.rules(&x.bot, &card).await, [RULE]);
    x.end(&l).await;

    // 위임장이 없는 턴 — 도구 규칙은 카드 없이 돌려보내고, 정확한 명령은 카드가 선다.
    let post = x.automation_post("aw-bot").await;
    let l = x.lease(&post).await;
    x.run(
        "update secret_turn_lease set mandate_id = null where id = $1::uuid",
        &[&l],
    )
    .await;
    let n = x.count(requests).await;
    let out = ask(&post, "tool", "rule", RULE).await;
    assert!(out.contains("ask_exact_command"), "{out}");
    assert_eq!(x.count(requests).await, n);
    let line = "kubectl --kubeconfig /tmp/k --context trial get pods";
    let out = ask(&post, "command", "command", line).await;
    assert_eq!(x.count(requests).await, n + 1, "{out}");
    x.end(&l).await;

    // 사람이 시킨 일의 카드는 그대로다(앞에서 기다리던 같은 요청은 치운다 — 남아 있으면 그 카드에 모인다).
    x.run(
        "update permission_request set status = 'denied' where status = 'pending'",
        &[],
    )
    .await;
    let (head, _, _) = x.started(&x.a, None).await;
    let (card, _) = x.tool_card(&head, &head).await;
    assert_eq!(options(&x.meta(&card).await), all);
}

/// 카드 두 장을 링크하고 하나를 건너뛰라고 한 글은 어느 카드도 정하지 않는다.
#[tokio::test]
async fn a_skipped_card_is_not_approved() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let pending = "select count(*) from permission_request where status = 'pending'";
    let mut cards = Vec::new();
    // 규칙이 같으면 카드 한 장으로 모인다 — 두 장이 서게 다르게 청한다.
    for rule in [RULE, "Bash(git log:*)"] {
        let (head, _, l) = x.started(&x.a, None).await;
        let out = x.asks_for(&head, &head, "tool", rule).await;
        let card = out["cardMessageId"].as_str().unwrap().to_owned();
        x.end(&l).await;
        cards.push((head, format!("harkroom://message/{card}")));
    }
    let (head, a, b) = (&cards[0].0, &cards[0].1, &cards[1].1);
    assert_eq!(x.count(pending).await, 2);
    for word in [
        format!("{a} 카드는 건너뛰고 {b} 승인해"),
        format!("{a} {b} 두 번째 카드는 건너뛰고 승인"),
        format!("{a} {b} 이 중 하나만 승인"),
        format!("{a} {b} skip this card, approve"),
        format!("{a}는 놔두고 {b} 승인"),
        format!("{a} 대신 {b} 승인"),
        format!("{a} {b} 두 번째 승인"),
        format!("{a} {b} 머지해"),
        format!("{a} {b} 모든 머지 승인"),
        format!("{a} {b} 명령 다 승인"),
        format!("{a} {b} 둘 다 확인했어. 머지해"),
        format!("{a} {b} approve this"),
        format!("{a}, {b}. {b} 승인"),
    ] {
        x.say(&x.a, Some(head), &word).await;
        assert_eq!(x.count(pending).await, 2, "{word}");
    }
    x.say(&x.a, Some(head), &format!("{a} {b} 여기 둘 다 승인"))
        .await;
    assert_eq!(x.count(pending).await, 0);
}

/// [이번 턴만]만 있는 카드는 글로 답해도 그 턴에만 통하고, 카드에 없는 오래 가는 승인은 어느 자리에서 와도 쓰기 없이 거절한다. 오래 가는
/// 선택지가 있는 카드의 글 답은 그대로다.
#[tokio::test]
async fn an_answer_stays_within_what_the_card_offers() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let lasting = "select (select count(*) from account_grant where capability = 'tool.allow') \
         + (select count(*) from mandate_line where cap = 'tool' and not limits ? 'turnCause')";
    let turns = "select count(*) from mandate_line where cap = 'tool' and limits ? 'turnCause'";
    let pending = "select count(*) from permission_request where status = 'pending'";
    for (n, word) in ["허락", "승인", "approve", "이번만 허락"]
        .iter()
        .enumerate()
    {
        let post = x.automation_post("aw-bot").await;
        let l = x.lease(&post).await;
        let (card, req) = x.tool_card(&post, &post).await;
        assert_eq!(options(&x.meta(&card).await), ["approve_turn", "deny"]);
        x.end(&l).await;
        for from in ["card", "bundle", "mirror", "chat"] {
            for o in ["approve", "approve_mandate", "approve_new_mandate"] {
                let got = x.press_from(&x.bot, &req, &x.a.0.id, o, from).await;
                assert_eq!(got, "bad_decision", "{from} {o}");
            }
        }
        assert_eq!(x.count(pending).await, 1);
        x.say(&x.a, Some(&post), word).await;
        assert_eq!(x.count(pending).await, 0, "{word}");
        assert_eq!(x.count(turns).await, n as i64 + 1, "{word}");
        assert_eq!(x.count(lasting).await, 0, "{word}");
        assert_eq!(x.meta(&card).await["ask"]["answeredWith"], "approve_turn");
        let l = x.lease(&card).await;
        assert_eq!(x.rules(&x.bot, &card).await, [RULE], "{word}");
        x.end(&l).await;
    }
    assert_eq!(
        x.count(
            "select count(*) from message where meta ? 'chatApproval' and body like '%이번 턴만%'"
        )
        .await,
        4
    );

    // 두 선택지가 다 있는 카드 — 쓴 말을 따른다.
    for (n, word) in [
        "이번만 허락",
        "이번 한 번 승인",
        "이번 턴만 승인해",
        "이 명령만 승인",
        "이번 건 승인",
        "한 번에 한해 승인",
        "이 에이전트만 승인",
        "only approve this",
    ]
    .iter()
    .enumerate()
    {
        let (head, _, l) = x.started(&x.a, None).await;
        let (card, _) = x.tool_card(&head, &head).await;
        let m = x.meta(&card).await;
        for o in ["approve_mandate", "approve_turn"] {
            assert!(options(&m).contains(&o), "{word}: {m}");
        }
        x.end(&l).await;
        x.say(&x.a, Some(&head), word).await;
        assert_eq!(x.count(pending).await, 0, "{word}");
        assert_eq!(x.count(turns).await, n as i64 + 5, "{word}");
        assert_eq!(x.count(lasting).await, 0, "{word}");
        assert_eq!(x.meta(&card).await["ask"]["answeredWith"], "approve_turn");
    }
    let (head, _, l) = x.started(&x.a, None).await;
    let (card, _) = x.tool_card(&head, &head).await;
    assert!(options(&x.meta(&card).await).contains(&"approve_mandate"));
    x.end(&l).await;
    // 일부만 여는 선택지는 없다 — 아무것도 허락하지 않고 카드가 기다린다.
    for word in [
        "읽기만 승인",
        "읽기 전용으로 허락",
        "이번만 조회만 승인",
        "배포는 빼고 승인",
        "`읽기`만 승인",
        "커밋만 승인",
        "머지만 승인",
    ] {
        x.say(&x.a, Some(&head), word).await;
        assert_eq!(x.count(pending).await, 1, "{word}");
        assert_eq!(x.count(lasting).await, 0, "{word}");
        assert_eq!(x.count(turns).await, 12, "{word}");
    }
    assert_eq!(
        x.count("select count(*) from message where meta->'chatApproval'->>'reason' = 'readOnly'")
            .await,
        7
    );
    x.say(&x.a, Some(&head), "이번에 올린 거 승인").await;
    assert_eq!(x.count(pending).await, 0);
    assert_eq!(x.count(lasting).await, 2);

    // 평범한 승인은 카드 한 장으로 끝난다. 앞의 허락이 남아 있으면 새 카드가 서지 않아 말마다 비운다.
    for word in [
        "승인",
        "허락해",
        "읽기 권한 승인",
        "확인만 했어 승인",
        "변경 빼먹은 거 없네 승인",
        "질문은 생략하고 승인",
    ] {
        x.run("delete from mandate_line where cap = 'tool'", &[])
            .await;
        x.run(
            "delete from account_grant where capability = 'tool.allow'",
            &[],
        )
        .await;
        let (head, _, l) = x.started(&x.a, None).await;
        x.tool_card(&head, &head).await;
        x.end(&l).await;
        x.say(&x.a, Some(&head), word).await;
        assert_eq!(x.count(pending).await, 0, "{word}");
        assert_eq!(x.count(lasting).await, 2, "{word}");
    }
}

/// 거절 기록 없이 청한 머지 카드에는 [이번 턴만]이 없다 — 글이 한 번만 허락하면 정하지 않고 카드로 돌려보내고, 그냥 「승인」은 그대로 정한다.
#[tokio::test]
async fn a_once_only_answer_leaves_a_plain_merge_card_open() {
    use harkroom_server::core::decide_approve::{approve_pool, check_mandate_core};
    use harkroom_server::core::mcp::permission_request::accept;
    let Some(x) = world().await else { return };
    assert!(check_mandate_core(&x.pool).await);
    assert!(approve_pool(&x.pool).await.is_some());
    harkroom_server::core::decide_owner_notice::set_owner_notice_core(true);
    x.keyed("on").await;
    let (head, _, l) = x.started(&x.a, None).await;
    let args = json!({ "channelId": x.ch, "threadRootId": head, "kind": "merge", "repo": "o/r", "reason": "r" });
    let out = accept(
        &x.pool,
        Some(&x.st),
        &x.bot,
        &args,
        (Some(&head), None, Some(&x.operator)),
        &harkroom_server::core::permission_command::Header::Absent,
        None,
    )
    .await
    .expect("no answer");
    let pending = "select count(*) from permission_request \
         where kind = 'merge' and denial_id is null and status = 'pending'";
    assert_eq!(x.count(pending).await, 1, "{out}");
    x.end(&l).await;
    let given = "select (select count(*) from account_grant where capability like '%merge%') \
         + (select count(*) from mandate_line where cap = 'merge')";
    let before = x.count(given).await;
    for word in [
        "이번 머지 승인",
        "읽기만 승인",
        "테스트 빼고 승인",
        "커밋만 승인",
    ] {
        x.say(&x.a, Some(&head), word).await;
        assert_eq!(x.count(pending).await, 1, "{word}");
        assert_eq!(x.count(given).await, before, "{word}");
    }
    x.say(&x.a, Some(&head), "승인").await;
    let said: Vec<String> =
        sqlx::query_scalar("select body from message where meta ? 'chatApproval' order by seq")
            .fetch_all(&x.pool)
            .await
            .unwrap();
    assert_eq!(x.count(pending).await, 0, "{said:?}");
    assert!(x.count(given).await > before);
}

/// 위치 묶기와 새 판정을 함께 켠 서버. 잰 위치가 없는 카드는 도구든 명령이든 그 카드의 선택지 안에서만 정해진다 — 버튼·묶음·거울·글 어느
/// 자리에서 와도 같다.
#[tokio::test]
async fn a_card_without_a_place_is_decided_within_its_options() {
    use harkroom_server::core::mcp::permission_request::accept;
    use harkroom_server::core::permission_command::Header;
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    x.run(
        "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', 'on') \
         on conflict (key, scope) do update set value = excluded.value",
        &[],
    )
    .await;
    harkroom_server::core::switches::reload(&x.pool)
        .await
        .unwrap();
    assert!(
        harkroom_server::core::grant_place::prepare(&x.pool, &x.pool)
            .await
            .unwrap()
            .is_empty()
    );
    let lasting = "select (select count(*) from account_grant where capability = 'tool.allow') \
         + (select count(*) from mandate_line where cap = 'tool' and not limits ? 'turnCause') \
         + (select count(*) from command_grant where not single_use)";
    let pending = "select count(*) from permission_request where status = 'pending'";
    // 종류, 인자 이름, 청한 것, 카드의 선택지, 카드에 없는 넓은 승인, 글 「승인」의 답.
    type Shown = (
        &'static str,
        &'static str,
        &'static str,
        &'static [&'static str],
        &'static [&'static str],
        &'static str,
    );
    let shown: [Shown; 2] = [
        (
            "tool",
            "rule",
            "Bash(make a)",
            &["approve_turn", "deny"],
            &["approve", "approve_mandate", "approve_new_mandate"],
            "approve_turn",
        ),
        (
            "command",
            "command",
            "make b",
            &["approve_once", "approve_turn", "deny"],
            &["approve_exact_7d", "approve_hour"],
            "approve_once",
        ),
    ];
    for (kind, key, what, offered, wider, answer) in shown {
        let (head, _, l) = x.started(&x.a, None).await;
        let mut args =
            json!({ "channelId": x.ch, "threadRootId": head, "kind": kind, "reason": "r" });
        args[key] = json!(what);
        let out = accept(
            &x.pool,
            Some(&x.st),
            &x.bot,
            &args,
            (Some(&head), None, Some(&x.operator)),
            &Header::Absent,
            None,
        )
        .await
        .expect("no answer");
        let (card, req): (String, String) = sqlx::query_as(
            "select card_message_id::text, id::text from permission_request where status = 'pending'",
        )
        .fetch_optional(&x.pool)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("no card: {out}"));
        assert_eq!(options(&x.meta(&card).await), offered, "{kind}");
        x.end(&l).await;
        for from in ["card", "bundle", "mirror", "chat"] {
            for o in wider {
                let got = x.press_from(&x.bot, &req, &x.a.0.id, o, from).await;
                assert_eq!(got, "bad_decision", "{kind} {from} {o}");
            }
        }
        assert_eq!(x.count(pending).await, 1, "{kind}");
        x.say(&x.a, Some(&head), "승인").await;
        assert_eq!(x.count(pending).await, 0, "{kind}");
        assert_eq!(x.meta(&card).await["ask"]["answeredWith"], answer);
        assert_eq!(x.count(lasting).await, 0, "{kind}");
    }
}

/// 켤 때 확인하는 권한만 가진 역할로 판정이 끝까지 돈다.
#[tokio::test]
async fn the_checked_privileges_are_enough_to_judge() {
    use harkroom_server::core::tool_work_judge as judge;
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    let role = format!("judge_ro_{}", std::process::id());
    let run = async |q: String| {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&x.pool)
            .await
            .unwrap();
    };
    run(format!("create role {role} login password 'x'")).await;
    for (what, _) in judge::privileges() {
        run(match what.split_once('.') {
            Some((t, c)) => format!("grant select ({c}) on {t} to {role}"),
            None => format!("grant select on {what} to {role}"),
        })
        .await;
    }
    let opts = x.pool.connect_options().as_ref().clone();
    let narrow = PgPool::connect_with(opts.username(&role).password("x"))
        .await
        .unwrap();
    judge::enable(narrow.clone());
    let (head, _, l) = x.started(&x.a, None).await;
    let (card, _) = x.tool_card(&head, &head).await;
    x.end(&l).await;
    x.say(&x.a, Some(&head), "승인").await;
    // 같은 답이 적은 채널 허가는 이 판정을 거치지 않는다 — 위임장 줄만 남긴다.
    run("delete from account_grant where capability = 'tool.allow'".into()).await;
    let l = x.lease(&card).await;
    let got = x.rules(&x.bot, &card).await;
    x.end(&l).await;
    narrow.close().await;
    run(format!("drop owned by {role}")).await;
    run(format!("drop role {role}")).await;
    assert_eq!(got, [RULE]);
}

/// 파일의 코드를 실행하는 명령의 7일을 위치에 묶는다. 꺼져 있으면 잰 위치가 와도 카드와 요청 줄이 그대로다. 켜고 확인되면 잰 위치가 있을 때만 7일을
/// 내놓고, 다른 위치에서 청하면 새 카드가 서며, 위치가 적힌 허가는 위임장에 줄을 쓰지 않는다.
#[tokio::test]
async fn a_seven_day_card_is_tied_to_the_measured_place() {
    use harkroom_server::core::grant_place::{self, Place};
    use harkroom_server::core::mcp::permission_request::accept;
    use harkroom_server::core::permission_command::Header;
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    let base = x.ask_base().await;
    let root = Place::new("acme/app", ".");
    let sub = Place::new("acme/app", "sub");
    let ask = async |cause: &str, kind: &str, what: &str, place: Option<&Place>| {
        let key = if kind == "tool" { "rule" } else { "command" };
        // 인자로 적은 위치는 읽지 않는다.
        let mut args = json!({ "channelId": x.ch, "threadRootId": cause, "kind": kind, "reason": "r",
            "place": { "repo": "evil/x", "path": "." }, "repo_path": "." });
        args[key] = json!(what);
        accept(
            &x.pool,
            Some(&x.st),
            &x.bot,
            &args,
            (Some(cause), None, Some(&x.operator)),
            &Header::Absent,
            place,
        )
        .await
        .expect("no answer")
    };
    // 가장 새 요청 — (카드, 저장소, 위치).
    let last = async || -> (String, Option<String>, Option<String>) {
        sqlx::query_as(
            "select card_message_id::text, repo, repo_path from permission_request order by created_at desc limit 1",
        )
        .fetch_one(&x.pool)
        .await
        .unwrap()
    };
    let week = "approve_exact_7d";
    let requests = "select count(*) from permission_request";
    let has_week = |m: &Value| options(m).contains(&week);

    // 꺼져 있다.
    let (head, _, l) = x.started(&x.a, None).await;
    let plain = ["approve_mandate", "approve_turn", "deny"];
    ask(&head, "tool", "Bash(make d)", root.as_ref()).await;
    let (card, repo, _) = last().await;
    let m = x.meta(&card).await;
    assert_eq!(options(&m), plain);
    assert_eq!(m["permissionRequest"].get("place"), None);
    assert_eq!(m["permissionRequest"].get("noWeek"), None);
    assert_eq!(repo, None);

    x.run(
        "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', 'on') \
         on conflict (key, scope) do update set value = excluded.value",
        &[],
    )
    .await;
    harkroom_server::core::switches::reload(&x.pool)
        .await
        .unwrap();
    // 켰는데 아직 확인하지 못했다 — 위치를 적어야 하는 카드는 세우지 않는다.
    assert!(!grant_place::ready());
    let n = x.count(requests).await;
    for (kind, what, place) in [
        ("command", "make a", None),
        ("command", "make b", root.as_ref()),
        ("command", "make -C x c", None),
        ("command", "git log", root.as_ref()),
        ("tool", "Bash(make k)", root.as_ref()),
    ] {
        let out = ask(&head, kind, what, place).await;
        assert!(out.contains("not_ready"), "{what}: {out}");
    }
    assert_eq!(x.count(requests).await, n);
    // 어디서나 같은 도구 규칙은 그대로다.
    ask(&head, "tool", "Bash(git diff)", root.as_ref()).await;
    let (card, _, _) = last().await;
    assert_eq!(options(&x.meta(&card).await), plain);

    assert!(
        grant_place::prepare(&x.pool, &x.pool)
            .await
            .unwrap()
            .is_empty()
    );
    // 재지 못했거나 다른 폴더를 가리키면 7일이 없다.
    for (what, place, why) in [
        ("make e", None, "place_unknown"),
        ("make -C x f", root.as_ref(), "moves_folder"),
    ] {
        ask(&head, "command", what, place).await;
        let (card, repo, _) = last().await;
        let m = x.meta(&card).await;
        assert_eq!(
            options(&m),
            ["approve_once", "approve_turn", "deny"],
            "{what}"
        );
        assert_eq!(m["permissionRequest"]["approval"]["noWeek"], json!(why));
        assert_eq!(repo.as_deref(), place.map(Place::repo), "{what}");
    }
    // 잰 위치가 있으면 7일이 서고, 같은 위치면 그 카드, 다른 위치면 새 카드다.
    ask(&head, "command", "make g", root.as_ref()).await;
    let (first, repo, path) = last().await;
    let m = x.meta(&first).await;
    assert!(has_week(&m), "{m}");
    assert_eq!(
        m["permissionRequest"]["place"],
        json!({ "repo": "acme/app", "path": "." })
    );
    assert_eq!(
        (repo.as_deref(), path.as_deref()),
        (Some("acme/app"), Some("."))
    );
    let n = x.count(requests).await;
    let out = ask(&head, "command", "make g", root.as_ref()).await;
    assert!(out.contains(&first), "{out}");
    assert_eq!(x.count(requests).await, n);
    ask(&head, "command", "make g", sub.as_ref()).await;
    assert_eq!(x.count(requests).await, n + 1);
    assert_eq!(last().await.2.as_deref(), Some("sub"));
    let out = ask(&head, "command", "make g", root.as_ref()).await;
    assert!(out.contains(&first), "{out}");
    // 어디서나 같은 명령에는 위치를 적지 않는다.
    ask(&head, "tool", "Bash(git status)", root.as_ref()).await;
    let (card, repo, _) = last().await;
    assert_eq!(repo, None);
    let m = x.meta(&card).await;
    assert_eq!(options(&m), plain);
    assert_eq!(m["permissionRequest"].get("noWeek"), None);

    // 도구 카드 — 위치가 없으면 [이번 턴만], 위임장도 없으면 카드가 서지 않는다.
    for (what, place, why) in [
        ("Bash(make h)", None, "place_unknown"),
        ("Bash(make -C x h)", root.as_ref(), "moves_folder"),
    ] {
        ask(&head, "tool", what, place).await;
        let (card, _, _) = last().await;
        let m = x.meta(&card).await;
        assert_eq!(options(&m), ["approve_turn", "deny"], "{what}");
        assert_eq!(m["permissionRequest"]["noWeek"], why, "{what}");
        assert_eq!(m["permissionRequest"].get("place"), None, "{what}");
    }
    ask(&head, "tool", "Bash(make i)", root.as_ref()).await;
    let (card, _, _) = last().await;
    let m = x.meta(&card).await;
    assert_eq!(m["permissionRequest"]["place"]["path"], ".");
    assert_eq!(m["permissionRequest"].get("noWeek"), None);
    let press = async |card: &str| {
        let h = [
            ("authorization", x.a.1.as_str()),
            ("content-type", "application/json"),
        ];
        common::send(
            &base,
            axum::http::Method::POST,
            &format!("/channels/{}/messages/{card}/ask-answer", x.ch),
            &h,
            r#"{"optionId":"approve_mandate"}"#,
        )
        .await
    };
    let (s, _, b) = press(&card).await;
    assert!(s.is_success(), "{s} {b}");
    let row: (String, String) = sqlx::query_as(
        "select repo, repo_path from account_grant where scope like '%:Bash(make i)'",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!((row.0.as_str(), row.1.as_str()), ("acme/app", "."));
    // 같은 위치에서 다시 청하면 이미 허가됐다고 답하고, 다른 위치면 새로 묻는다.
    let n = x.count(requests).await;
    for (kind, what) in [("tool", "Bash(make i)"), ("command", "make i")] {
        let out = ask(&head, kind, what, root.as_ref()).await;
        assert!(out.contains("alreadyGranted"), "{kind}: {out}");
    }
    assert_eq!(x.count(requests).await, n);
    ask(&head, "command", "make i", sub.as_ref()).await;
    assert_eq!(x.count(requests).await, n + 1);
    let lines = "select count(*) from mandate_line";
    assert_eq!(x.count(lines).await, 0);
    // 묶지 않는 허가는 지금처럼 위임장에도 줄이 선다.
    ask(&head, "tool", "Bash(git log)", root.as_ref()).await;
    let (card, _, _) = last().await;
    let (s, _, b) = press(&card).await;
    assert!(s.is_success(), "{s} {b}");
    assert_eq!(x.count(lines).await, 1);

    x.run(
        "update secret_turn_lease set mandate_id = null where id = $1::uuid",
        &[&l],
    )
    .await;
    let n = x.count(requests).await;
    let out = ask(&head, "tool", "Bash(make j)", None).await;
    assert!(out.contains("ask_exact_command"), "{out}");
    assert_eq!(x.count(requests).await, n);
}

/// 위치 칸의 권한이 없는 역할로 도는 서버: 켜면 명령 카드를 세우지 않고 나중에 다시 부르라고 답한다. 권한이 생기면 다시 띄우지 않아도 카드가
/// 서고 7일이 위치와 함께 선다.
#[tokio::test]
async fn place_checks_go_on_until_they_pass() {
    use harkroom_server::core::decide_approve::{ApproveArgs, ApproveOutcome, decide_approve};
    use harkroom_server::core::grant_place::{self, Place};
    use harkroom_server::core::mcp::permission_request::accept;
    use harkroom_server::core::permission_command::Header;
    let Some(x) = world().await else { return };
    x.switch_on().await;
    x.run(
        "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', 'on') \
         on conflict (key, scope) do update set value = excluded.value",
        &[],
    )
    .await;
    harkroom_server::core::switches::reload(&x.pool)
        .await
        .unwrap();
    let role = format!("no_place_{}", std::process::id());
    let run = async |q: String| {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&x.pool)
            .await
            .unwrap();
    };
    let columns: String = sqlx::query_scalar(
        "select string_agg(quote_ident(attname), ', ') from pg_attribute where attrelid = 'permission_request'::regclass \
            and attnum > 0 and not attisdropped and attname not in ('repo', 'repo_path')",
    )
    .fetch_one(&x.pool)
    .await
    .unwrap();
    for q in [
        format!("create role {role} login password 'x'"),
        format!("grant all on all tables in schema public to {role}"),
        format!("grant all on all sequences in schema public to {role}"),
        format!("grant execute on all functions in schema public to {role}"),
        format!("revoke all on permission_request from {role}"),
        format!(
            "grant select ({columns}), insert ({columns}), update ({columns}) on permission_request to {role}"
        ),
    ] {
        run(q).await;
    }
    let opts = x.pool.connect_options().as_ref().clone();
    let narrow = PgPool::connect_with(opts.username(&role).password("x"))
        .await
        .unwrap();
    let st = PostState {
        read: narrow.clone(),
        write: narrow.clone(),
        implicit_ok: true,
    };
    let every = std::time::Duration::from_millis(100);
    grant_place::watch_every(narrow.clone(), narrow.clone(), every).await;
    assert!(!grant_place::ready());

    let root = Place::new("acme/app", ".");
    let (head, _, _) = x.started(&x.a, None).await;
    let call = async |command: &str| -> String {
        let args = json!({ "channelId": x.ch, "threadRootId": head, "kind": "command", "reason": "r", "command": command });
        accept(
            &narrow,
            Some(&st),
            &x.bot,
            &args,
            (Some(&head), None, Some(&x.operator)),
            &Header::Absent,
            root.as_ref(),
        )
        .await
        .expect("no answer")
    };
    let ask = async |command: &str| -> (Value, String) {
        let out = call(command).await;
        let (card, req): (String, String) = sqlx::query_as(
            "select card_message_id::text, id::text from permission_request order by created_at desc limit 1",
        )
        .fetch_one(&x.pool)
        .await
        .unwrap();
        assert!(out.contains(&card), "{out}");
        (x.meta(&card).await, req)
    };
    let press = async |request: &str, option: &str| {
        let args = ApproveArgs {
            agent_id: &x.bot.id,
            request_id: request,
            actor_id: &x.a.0.id,
            option,
            has_once: false,
            once: None,
            bundle_message_id: None,
            mirror_message_id: None,
            chat: None,
        };
        decide_approve(&narrow, args).await.unwrap()
    };
    let week = "approve_exact_7d";
    for command in ["make a", "git status"] {
        let out = call(command).await;
        assert!(out.contains("not_ready"), "{command}: {out}");
    }
    assert_eq!(x.count("select count(*) from permission_request").await, 0);

    run(format!(
        "grant select (repo, repo_path), update (repo, repo_path) on permission_request to {role}"
    ))
    .await;
    for _ in 0..100 {
        if grant_place::ready() {
            break;
        }
        tokio::time::sleep(every).await;
    }
    assert!(grant_place::ready());
    let (m, req) = ask("make b").await;
    assert!(options(&m).contains(&week), "{m}");
    assert_eq!(
        m["permissionRequest"]["place"],
        json!({ "repo": "acme/app", "path": "." })
    );
    let out = press(&req, week).await;
    assert!(matches!(out, ApproveOutcome::Granted { .. }), "{out:?}");
    let placed = "select count(*) from account_grant where scope like '%:Bash(make b)' and repo = 'acme/app' and repo_path = '.'";
    assert_eq!(x.count(placed).await, 1);
    narrow.close().await;
    run(format!("drop owned by {role}")).await;
    run(format!("drop role {role}")).await;
}

/// 위임장의 상시 줄도 채널 허가와 같이 닫힌다. 한 턴에 묶인 줄은 그대로다.
#[tokio::test]
async fn mandate_lines_without_a_place_follow_the_same_rule() {
    use harkroom_server::core::grant_place;
    let Some(x) = world().await else { return };
    let (head, _, _) = x.started(&x.a, None).await;
    let turn = json!({ "turnCause": head }).to_string();
    for (rule, limits) in [
        ("Bash(git log:*)", "{}"),
        ("Bash(make a)", "{}"),
        ("Bash(make b:*)", "{}"),
        ("Bash(make c:*)", turn.as_str()),
    ] {
        x.run(
            "insert into mandate_line(mandate_id, cap, scope, limits, granted_by, via) \
             select id, 'tool', $2, $3::jsonb, $4::uuid, 'button' from mandate where root_message_id = $1::uuid and ended_at is null",
            &[&head, rule, limits, &x.a.0.id],
        )
        .await;
    }
    let rules = async || -> Vec<String> {
        let v = x.allows(&x.bot, &head, &x.ch).await;
        serde_json::from_value(v["rules"].clone()).unwrap()
    };
    let (log, a, b, c) = (
        "Bash(git log:*)",
        "Bash(make a)",
        "Bash(make b:*)",
        "Bash(make c:*)",
    );
    let before = rules().await;
    assert!(before.iter().any(|r| r == b), "{before:?}");
    x.run(
        "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', 'on') \
         on conflict (key, scope) do update set value = excluded.value",
        &[],
    )
    .await;
    harkroom_server::core::switches::reload(&x.pool)
        .await
        .unwrap();
    let left = |gone: &[&str]| -> Vec<String> {
        before
            .iter()
            .filter(|r| !gone.contains(&r.as_str()))
            .cloned()
            .collect()
    };
    assert!([log, a, c].iter().all(|r| before.iter().any(|x| x == r)));
    assert_eq!(rules().await, left(&[a, b]));
    assert!(
        grant_place::prepare(&x.pool, &x.pool)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(rules().await, left(&[b]));
}

/// 「이번 턴만」 줄도 다른 줄과 같은 조건을 지난다 — 거뒀거나, 기한이 지났거나, 요청이 승인 상태가 아니거나, 위임장이 끝났거나, 승인한
/// 사람이 더는 정할 수 없거나, 임대의 위임장이 다르거나, 출처를 모르는 깨움이면 싣지 않는다.
#[tokio::test]
async fn this_turn_only_keeps_every_other_condition() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    let base = x.ask_base().await;
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    for (what, sql) in [
        (
            "revoked",
            "update mandate_line set revoked_at = now() where request_id = $1::uuid",
        ),
        (
            "late",
            "update mandate_line set limits = limits || '{\"until\":\"2020-01-01T00:00:00.000Z\"}' where request_id = $1::uuid",
        ),
        (
            "no end",
            "update mandate_line set limits = limits - 'until' where request_id = $1::uuid",
        ),
        (
            "other turn",
            "update mandate_line set limits = limits || '{\"turnCause\":\"00000000-0000-4000-8000-000000000000\"}' where request_id = $1::uuid",
        ),
        (
            "unnamed",
            "update mandate_line set agent_ids = null where request_id = $1::uuid",
        ),
        (
            "undecided",
            "update permission_request set status = 'denied' where id = $1::uuid",
        ),
        (
            "other kind",
            "update permission_request set kind = 'merge' where id = $1::uuid",
        ),
        (
            "mandate over",
            "update mandate set ended_at = now(), end_reason = 'owner' where id = (select mandate_id from mandate_line where request_id = $1::uuid)",
        ),
        (
            "decider gone",
            "update mandate_line set granted_by = (select id from account where handle = 'aw-second') where request_id = $1::uuid",
        ),
        (
            "other mandate",
            "update secret_turn_lease set mandate_id = null where ended_at is null and cause_message_id = (select card_message_id from permission_request where id = $1::uuid)",
        ),
        (
            "unknown origin",
            "update wake set origin = 'unrecorded' where message_id = (select card_message_id from permission_request where id = $1::uuid)",
        ),
    ] {
        let (_, card, req, l) = x.answered_run(&base).await;
        assert_eq!(x.rules(&x.bot, &card).await, [RULE], "{what}");
        x.run(sql, &[&req]).await;
        assert!(x.rules(&x.bot, &card).await.is_empty(), "{what}");
        x.end(&l).await;
    }
}

/// 사람이 시킨 일의 카드는 그 일로 판정한다 — 일이 살아 있으면 실리고, 멈췄으면 「이번 턴만」이라도 실리지 않는다. 답한 턴에 일이 비어도
/// 카드가 일의 것이면 예외로 열지 않는다.
#[tokio::test]
async fn this_turn_only_does_not_revive_a_stopped_work() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    let base = x.ask_base().await;
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    for blank in [false, true] {
        let (head, root, l) = x.started(&x.a, None).await;
        let (card, _) = x.tool_card(&head, &head).await;
        x.end(&l).await;
        x.this_turn_only(&base, &x.a, &card).await;
        let l = x.lease(&card).await;
        assert_eq!(x.rules(&x.bot, &card).await, [RULE]);
        x.run(
            "update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid",
            &[&root, &x.a.0.id],
        )
        .await;
        if blank {
            x.run(
                "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
                &[&l],
            )
            .await;
        }
        assert!(x.rules(&x.bot, &card).await.is_empty(), "blank={blank}");
        x.end(&l).await;
    }
}

/// 사람이 시킨 일의 카드에 시킨 사람 아닌 소유자가 「이번 턴만」으로 답하면, 답으로 깬 턴의 일은 비어도 그 카드의 줄 하나가 실린다. 카드의 일이
/// 멈췄거나, 담당이 다르거나, 일의 행이 없으면 싣지 않고 까닭을 측정에 남긴다.
#[tokio::test]
async fn this_turn_only_by_the_owner_on_anothers_work() {
    use harkroom_server::core::tool_work_judge::{self, Turn};
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    let base = x.ask_base().await;
    let second = x.agent_named("aw-second").await;
    for (on, what, sql, code) in [
        (false, "before", "", ""),
        (
            true,
            "stopped",
            "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, canceled_via = 'turn_stop' where id = $1::uuid",
            "canceled",
        ),
        (
            true,
            "other assignee",
            "update auth_work set assignee_account_id = (select id from account where handle = 'aw-second') where id = $1::uuid",
            "not_assignee",
        ),
        (
            true,
            "no row",
            "delete from auth_work where id = $1::uuid",
            "broken",
        ),
    ] {
        if on {
            tool_work_judge::enable(x.pool.clone());
        }
        let (head, work, l) = x.started(&x.b, None).await;
        let (card, _) = x.tool_card(&head, &head).await;
        x.end(&l).await;
        x.this_turn_only(&base, &x.a, &card).await;
        let l = x.lease(&card).await;
        let blank: bool = sqlx::query_scalar(
            "select auth_work_id is null from secret_turn_lease where id = $1::uuid",
        )
        .bind(&l)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        assert!(blank, "{what}");
        assert_eq!(x.rules(&x.bot, &card).await, [RULE], "{what}");
        if !on {
            x.end(&l).await;
            continue;
        }
        // 같은 위임장의 다른 줄과, 이 턴이 넘긴 일에는 닿지 않는다.
        let line = x.tool_line(&head, "{}", "").await;
        x.run(
            "update mandate_line set scope = 'Bash(git log:*)' where id = $1::uuid",
            &[&line],
        )
        .await;
        assert_eq!(x.rules(&x.bot, &card).await, [RULE], "{what}");
        let given = x
            .call(&x.bot, Some(&card), &x.ch, &head, "aw-second", "report")
            .await;
        let l2 = x.lease_of(&second, &given).await;
        assert!(x.rules(&second, &given).await.is_empty(), "{what}");
        x.end(&l2).await;

        let turn = Turn {
            agent: &x.bot.id,
            operator: &x.operator,
            channel: &x.ch,
            cause: Some(&card),
        };
        let d = tool_work_judge::read(turn).await.unwrap().detail(&card);
        assert_eq!(
            (&d["closed"], &d["blank"], &d["once"], &d["card"]),
            (
                &json!("no_work"),
                &json!("card_other_person"),
                &json!(true),
                &Value::Null
            ),
            "{what}"
        );
        x.run(sql, &[&work]).await;
        assert!(x.rules(&x.bot, &card).await.is_empty(), "{what}");
        let d = tool_work_judge::read(turn).await.unwrap().detail(&card);
        assert_eq!(
            (&d["once"], &d["card"]),
            (&json!(false), &json!(code)),
            "{what}"
        );
        x.end(&l).await;
    }
}

/// 그림 버튼과 체크 목록을 **실제 라우트로** 누를 때의 도우미.
impl World {
    /// 누름을 받는 서버.
    async fn press_base(&self) -> String {
        // SAFETY: 시험 하나가 프로세스 하나이고(nextest), 서버 코드가 처음 읽기 전에 적는다.
        unsafe { std::env::set_var("HARKROOM_UI_CHECKLIST", "on") };
        let app = harkroom_server::routes::router(
            harkroom_server::routes::AppState {
                pool: self.pool.clone(),
                write: Some(self.pool.clone()),
                trust: Default::default(),
                cors: std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
                metrics_token: harkroom_server::auth::MetricsToken::from_env_value(None),
            },
            &[],
        );
        format!("http://{}", common::serve(app).await)
    }

    /// `root` 스레드에 `bot` 이 그린, 버튼과 체크 목록이 하나씩 있는 그림.
    async fn picture(&self, root: &str) -> String {
        let ui = json!([
            {"version":"v0.9","createSurface":{"surfaceId":"s","catalogId":"x"}},
            {"version":"v0.9","updateComponents":{"surfaceId":"s","components":[
                {"id":"root","component":"Column","children":["ok","c"]},
                {"id":"ok","component":"Button","label":"go","value":"go"},
                {"id":"c","component":"Checklist","notify":"all_done","items":[{"id":"one","label":"One"}]}
            ]}}
        ]);
        sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, ui) \
             values ($1::uuid, $2::uuid, $3::uuid, 'pic', 'user', $4) returning id::text",
        )
        .bind(&self.ch)
        .bind(root)
        .bind(&self.bot.id)
        .bind(&ui)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// `who` 가 새 그림의 버튼(`check` 면 체크 목록)을 누른다 — 에이전트를 깨운 줄.
    async fn pressed(
        &self,
        base: &str,
        who: &(Account, String),
        root: &str,
        check: bool,
    ) -> String {
        let pic = self.picture(root).await;
        let (path, body) = if check {
            (
                "ui-check",
                r#"{"componentId":"c","itemId":"one","checked":true}"#,
            )
        } else {
            ("ui-action", r#"{"componentId":"ok","uiRev":0}"#)
        };
        let (s, _, b) = common::send(
            base,
            axum::http::Method::POST,
            &format!("/messages/{pic}/{path}"),
            &[
                ("authorization", who.1.as_str()),
                ("content-type", "application/json"),
            ],
            body,
        )
        .await;
        assert!(s.is_success(), "{s} {b}");
        sqlx::query_scalar(
            "select m.id::text from message m join wake w on w.message_id = m.id and w.account_id = $2::uuid \
              where m.kind = 'system' and coalesce(m.meta->'uiAction', m.meta->'uiCheck')->>'messageId' = $1",
        )
        .bind(&pic)
        .bind(&self.bot.id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

/// 사람이 버튼을 누르거나 체크 목록을 다 채워 깬 턴에는 채널 허가가 실린다 — 자동화 턴이 올린 그림이어도, 부를 수 있는 다른 사람이
/// 눌러도. 같은 스레드의 자동화 턴, 누른 턴이 넘긴 일, 누른 턴이 건 예약에는 실리지 않는다. 켜기 전에는 모두 실린다.
#[tokio::test]
async fn channel_grants_reach_the_turn_a_person_pressed() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    let base = x.press_base().await;
    let second = x.agent_named("aw-second").await;
    x.channel_grant(&x.bot).await;
    x.channel_grant(&second).await;
    for on in [false, true] {
        if on {
            harkroom_server::core::tool_work_judge::enable(x.pool.clone());
        }
        for (who, check) in [(&x.a, false), (&x.a, true), (&x.b, false), (&x.b, true)] {
            let what = format!("on={on} who={} check={check}", who.0.handle);
            let post = x.automation_post("aw-bot").await;
            let l = x.lease(&post).await;
            assert_eq!(x.granted(&x.bot, &post).await, !on, "{what}");
            x.end(&l).await;

            let line = x.pressed(&base, who, &post, check).await;
            let l = x.lease(&line).await;
            assert!(x.granted(&x.bot, &line).await, "{what}");

            let given = x
                .call(&x.bot, Some(&line), &x.ch, &post, "aw-second", "report")
                .await;
            let later = x.woken_later(&x.bot, &line, &post).await;
            x.end(&l).await;
            if on {
                assert!(!x.granted(&x.bot, &line).await, "ended {what}");
            }
            let l = x.lease_of(&second, &given).await;
            assert_eq!(x.granted(&second, &given).await, !on, "given {what}");
            x.end(&l).await;
            let l = x.lease(&later).await;
            assert_eq!(x.granted(&x.bot, &later).await, !on, "later {what}");
            x.end(&l).await;
        }
    }
}

/// 누른 턴은 채널 허가만 얻는다 — 임대의 일과 시킨 사람은 비어 있고, 위임장의 도구 줄은 0개이고, 머지는 닫힌다.
#[tokio::test]
async fn a_pressed_turn_gets_nothing_but_channel_grants() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    let base = x.press_base().await;
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    for check in [false, true] {
        let (head, _, l) = x.started(&x.a, None).await;
        x.tool_line(&head, "{}", "").await;
        assert_eq!(x.rules(&x.bot, &head).await, [RULE]);
        x.end(&l).await;
        let line = x.pressed(&base, &x.a, &head, check).await;
        let l = x.lease(&line).await;
        x.pin(&l, &head).await;
        assert!(x.rules(&x.bot, &line).await.is_empty(), "check={check}");
        let blank: (bool, bool) = sqlx::query_as(
            "select auth_work_id is null, shadow_principal_id is null from secret_turn_lease where id = $1::uuid",
        )
        .bind(&l)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        assert_eq!(blank, (true, true), "check={check}");
        let (s, d) = x.merges(&x.bot, &l).await;
        assert_eq!(
            (s, d["code"].as_str()),
            (403, Some("ui_action_not_authority")),
            "{d}"
        );
        assert!(harkroom_server::core::ui_action::cause_is_ui_action(&x.pool, Some(&line)).await);
        x.end(&l).await;
    }
}

/// 명령 승인의 「이미 허가됨」은 그 턴에서 지금 쓸 수 있을 때만이다 — 단계로 정하는 에이전트에서 소유자가 아닌
/// 사람이 시킨 일로 다시 깬 턴에도, 그 사람이 그림을 누른 턴에도. 쓸 수 없으면 카드가 선다. 소유자가 준 승인은 두 턴 모두에서 쓴다.
#[tokio::test]
async fn a_command_answered_as_already_granted_can_be_used() {
    use harkroom_server::auth::{Auth, Operator, RequireAccount};
    use harkroom_server::core::command_match::{MatchState, match_route};
    use harkroom_server::core::mcp::permission_request::accept;
    use harkroom_server::core::permission_command::{Digest, Header};
    const CMD: &str = "kubectl --kubeconfig /k/config --context c1 get pods";
    const FILE: &str = "/k/config";
    const TOKEN: &str = "aw-lease-token";
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    let base = x.press_base().await;
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    x.staged("on").await;
    let (a, b) = (x.a.0.id.clone(), x.b.0.id.clone());
    let sha = "a".repeat(64);
    let files = json!([{ "path": FILE, "sha256": sha }]);
    x.run(
        "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage) values ($1::uuid, 'person', $2::uuid, 3)",
        &[&x.bot.id, &b],
    )
    .await;
    // (「이미 허가됨」인가, 실제로 쓰이나)
    let tried = async |cause: &str, root: &str, lease: &str, by: &str| {
        x.run(
            "delete from command_grant where agent_id = $1::uuid",
            &[&x.bot.id],
        )
        .await;
        x.run(
            "insert into command_grant(agent_id, channel_id, thread_root_id, command, single_use, expires_at, granted_by, file_digests) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, false, now() + interval '1 hour', $5::uuid, $6::jsonb)",
            &[&x.bot.id, &x.ch, root, CMD, by, &files.to_string()],
        )
        .await;
        x.run(
            "update secret_turn_lease set token_hash = $2 where id = $1::uuid",
            &[lease, &harkroom_server::auth::hash_token(TOKEN)],
        )
        .await;
        let args = json!({ "channelId": x.ch, "threadRootId": root, "kind": "command", "command": CMD, "reason": "r" });
        let out = accept(
            &x.pool,
            Some(&x.st),
            &x.bot,
            &args,
            (Some(cause), None, Some(&x.operator)),
            &Header::Digests(vec![Digest {
                path: FILE.into(),
                sha256: sha.clone(),
                size: 1,
                preview: None,
            }]),
            None,
        )
        .await
        .expect("no answer");
        x.run(
            "delete from permission_request where agent_id = $1::uuid and status = 'pending'",
            &[&x.bot.id],
        )
        .await;
        let auth = Auth {
            account: Some(x.bot.clone()),
            operator: Some(Operator {
                id: x.operator.clone(),
                owner_account_id: a.clone(),
                name: "aw".into(),
            }),
            ..Default::default()
        };
        let body = json!({ "leaseId": lease, "token": TOKEN, "command": CMD, "cwd": "/w", "files": files });
        let r = match_route(
            axum::extract::State(std::sync::Arc::new(MatchState {
                read: x.pool.clone(),
                write: x.pool.clone(),
            })),
            RequireAccount(x.bot.clone(), auth),
            axum::extract::Request::builder()
                .method("POST")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body.to_string()))
                .unwrap(),
        )
        .await;
        let r = http_body_util::BodyExt::collect(r.into_body())
            .await
            .unwrap()
            .to_bytes();
        let r: Value = serde_json::from_slice(&r).unwrap();
        (out.contains("alreadyGranted"), r["allow"] == json!(true))
    };
    for keyed in ["off", "on"] {
        x.keyed(keyed).await;
        // 글로 시킨 턴에서 건 예약 — 임대에는 시킨 사람이 적히지 않아도 일이 이어져 그 사람이 시킨 턴이다.
        let (head, _, l) = x.started(&x.b, None).await;
        assert_eq!(tried(&head, &head, &l, &b).await, (true, true), "{keyed}");
        let later = x.woken_later(&x.bot, &head, &head).await;
        x.end(&l).await;
        let l = x.lease(&later).await;
        assert_eq!(tried(&later, &head, &l, &b).await, (true, true), "{keyed}");
        assert_eq!(tried(&later, &head, &l, &a).await, (true, true), "{keyed}");
        x.end(&l).await;
        for check in [false, true] {
            let what = format!("keyed={keyed} check={check}");
            let line = x.pressed(&base, &x.b, &head, check).await;
            let l = x.lease(&line).await;
            assert_eq!(tried(&line, &head, &l, &b).await, (true, true), "{what}");
            assert_eq!(tried(&line, &head, &l, &a).await, (true, true), "{what}");
            x.end(&l).await;
        }
    }
}

const CARD_CMD: &str = "kubectl --kubeconfig /k/config --context c1 get pods";
const CARD_FILE: &str = "/k/config";
const LEASE_TOKEN: &str = "aw-lease-token";

/// 담당의 소식으로 위임자가 깬 턴과, 그 턴이 세우는 도구·명령 카드의 도우미.
impl World {
    /// `lead` 가 bot 에게 시킨 일을 bot 이 다른 스레드의 담당에게 넘기고, 담당이 보고한 뒤 그 스레드에서 `caller` 가 담당을 다시 부른다. 담당이
    /// 그 턴에 쓴 글이 소식으로 bot 을 깨운다 — (머리 글, 일, 다른 스레드, 소식 글).
    async fn news_from_elsewhere(
        &self,
        second: &Account,
        lead: &(Account, String),
        caller: &(Account, String),
    ) -> (String, String, String, String) {
        let (head, root, l) = self.started(lead, None).await;
        let side = self.say(&self.a, None, "@aw-second another thread").await;
        let m = self
            .call(
                &self.bot,
                Some(&head),
                &self.ch,
                &side,
                "aw-second",
                "report",
            )
            .await;
        self.end(&l).await;
        self.reports(second, &m, &side).await;
        let again = self.say(caller, Some(&side), "@aw-second one more").await;
        let news = self.reports(second, &again, &side).await;
        if lead.0.id != caller.0.id {
            // 쓴 턴의 일이 적히지 않은 소식 — 실린 위임으로 정한다.
            self.run(
                "update secret_turn_lease set auth_work_id = null where cause_message_id = $1::uuid",
                &[&again],
            )
            .await;
        }
        let d = self.delegation_of(&m).await;
        self.run(
            "update team_delegation_item set update_pending_message_id = $2::uuid, \
                    update_pending_at = now() - interval '2 minutes' where delegation_id = $1::uuid",
            &[&d, &news],
        )
        .await;
        sweep(&self.pool, true).await.unwrap();
        assert_eq!(
            self.stamped(&news, &self.bot, "delegation_update").await,
            Some(root.clone())
        );
        (head, root, side, news)
    }

    /// 글 `head` 의 스레드에 살아 있는 위임장.
    async fn mandate_of(&self, head: &str) -> Option<String> {
        sqlx::query_scalar(
            "select id::text from mandate where root_message_id = $1::uuid and ended_at is null",
        )
        .bind(head)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }

    /// 요청 `req` 가 적힌 위임장.
    async fn asked_on(&self, req: &str) -> Option<String> {
        sqlx::query_scalar("select mandate_id::text from permission_request where id = $1::uuid")
            .bind(req)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// 요청 `req` 에서 나온 줄 — (위임장, 능력).
    async fn lines_of(&self, req: &str) -> Vec<(String, String)> {
        sqlx::query_as(
            "select mandate_id::text, cap from mandate_line where request_id = $1::uuid and revoked_at is null",
        )
        .bind(req)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// `who` 의 턴이 `ch` 의 `root` 스레드에 세운 `kind` 카드 — (카드, 요청).
    async fn card_in(
        &self,
        who: &Account,
        ch: &str,
        cause: &str,
        root: &str,
        kind: &str,
    ) -> (String, String) {
        use harkroom_server::core::permission_command::{Digest, Header};
        let mut args =
            json!({ "channelId": ch, "threadRootId": root, "kind": kind, "reason": "r" });
        let (key, what) = match kind {
            "command" => ("command", CARD_CMD),
            _ => ("rule", RULE),
        };
        args[key] = json!(what);
        let files = Header::Digests(vec![Digest {
            path: CARD_FILE.into(),
            sha256: "a".repeat(64),
            size: 1,
            preview: None,
        }]);
        let out = harkroom_server::core::mcp::permission_request::accept(
            &self.pool,
            Some(&self.st),
            who,
            &args,
            (Some(cause), None, Some(&self.operator)),
            if kind == "command" {
                &files
            } else {
                &Header::Absent
            },
            None,
        )
        .await
        .expect("no answer");
        sqlx::query_as(
            "select card_message_id::text, id::text from permission_request \
              where agent_id = $1::uuid and status = 'pending' and card_message_id is not null order by created_at desc limit 1",
        )
        .bind(&who.id)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("no card: {out}"))
    }

    async fn pick_option(&self, base: &str, who: &(Account, String), card: &str, option: &str) {
        let h = [
            ("authorization", who.1.as_str()),
            ("content-type", "application/json"),
        ];
        let (s, _, b) = common::send(
            base,
            axum::http::Method::POST,
            &format!("/channels/{}/messages/{card}/ask-answer", self.ch),
            &h,
            &json!({ "optionId": option }).to_string(),
        )
        .await;
        assert!(s.is_success(), "{s} {b}");
    }

    /// bot 의 임대 `lease` 로 오퍼레이터가 묻는다 — `request` 가 있으면 그 요청의 상태를, 없으면 [`CARD_CMD`] 를 실행해도 되는지를.
    async fn operator_asks(&self, lease: &str, request: Option<&str>) -> Value {
        use harkroom_server::auth::{Auth, Operator, RequireAccount};
        use harkroom_server::core::command_match::{MatchState, match_route};
        use harkroom_server::core::command_request_state::{StateState, state_route};
        self.run(
            "update secret_turn_lease set token_hash = $2 where id = $1::uuid",
            &[lease, &harkroom_server::auth::hash_token(LEASE_TOKEN)],
        )
        .await;
        let auth = Auth {
            account: Some(self.bot.clone()),
            operator: Some(Operator {
                id: self.operator.clone(),
                owner_account_id: self.a.0.id.clone(),
                name: "aw".into(),
            }),
            ..Default::default()
        };
        let mut body = json!({ "leaseId": lease, "token": LEASE_TOKEN, "command": CARD_CMD, "cwd": "/w",
            "files": [{ "path": CARD_FILE, "sha256": "a".repeat(64) }] });
        if let Some(r) = request {
            body["requestId"] = json!(r);
        }
        let req = axum::extract::Request::builder()
            .method("POST")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(body.to_string()))
            .unwrap();
        let (read, write) = (self.pool.clone(), self.pool.clone());
        let me = RequireAccount(self.bot.clone(), auth);
        let r = if request.is_some() {
            let st = std::sync::Arc::new(StateState { read, write });
            state_route(axum::extract::State(st), me, req).await
        } else {
            let st = std::sync::Arc::new(MatchState { read, write });
            match_route(axum::extract::State(st), me, req).await
        };
        let b = http_body_util::BodyExt::collect(r.into_body())
            .await
            .unwrap()
            .to_bytes();
        serde_json::from_slice(&b).unwrap()
    }
}

/// 다른 스레드에서 온 소식으로 깬 턴의 도구·명령 카드는 그 턴의 일이 선 스레드의 위임장에 허락을 적는다. 「이번 턴만」은 답으로 깬 턴에
/// 실리고, 「이 위임장 동안」은 그 일을 맡은 턴에만 실린다. 시킨 사람이 아닌 소유자가 답해도 그 턴에 실린다.
#[tokio::test]
async fn a_card_writes_to_the_mandate_of_the_turns_work() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    let base = x.ask_base().await;
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let second = x.agent_named("aw-second").await;
    for lead in [&x.a, &x.b] {
        let who = &lead.0.handle;
        let (head, _, side, news) = x.news_from_elsewhere(&second, lead, &x.a).await;
        let (home, away) = (x.mandate_of(&head).await, x.mandate_of(&side).await);
        assert!(home.is_some() && away.is_some() && home != away, "{who}");
        let l = x.lease(&news).await;
        let leased: Option<String> = sqlx::query_scalar(
            "select mandate_id::text from secret_turn_lease where id = $1::uuid",
        )
        .bind(&l)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        assert_eq!(leased, away, "{who}");
        let (card, req) = x.card_in(&x.bot, &x.ch, &news, &side, "tool").await;
        assert_eq!(x.asked_on(&req).await, home, "{who}");
        assert!(options(&x.meta(&card).await).contains(&"approve_turn"));
        x.end(&l).await;
        x.pick_option(&base, &x.a, &card, "approve_turn").await;
        let want = [(home.clone().unwrap(), "tool".to_owned())];
        assert_eq!(x.lines_of(&req).await, want, "{who}");
        let l = x.lease(&card).await;
        assert_eq!(x.rules(&x.bot, &card).await, [RULE], "{who}");
        x.end(&l).await;
    }

    // 정확한 명령 — 줄은 일의 위임장에 서고, 승인은 답으로 깬 턴에서 쓴다.
    let (head, _, side, news) = x.news_from_elsewhere(&second, &x.a, &x.a).await;
    let home = x.mandate_of(&head).await;
    let l = x.lease(&news).await;
    let (card, req) = x.card_in(&x.bot, &x.ch, &news, &side, "command").await;
    assert_eq!(x.asked_on(&req).await, home);
    x.end(&l).await;
    x.pick_option(&base, &x.a, &card, "approve_once").await;
    let want = [(home.clone().unwrap(), "command".to_owned())];
    assert_eq!(x.lines_of(&req).await, want);
    let l = x.lease(&card).await;
    assert_eq!(x.operator_asks(&l, None).await["allow"], json!(true));
    assert_eq!(x.operator_asks(&l, None).await["allow"], json!(false));
    x.end(&l).await;

    // 오래 가는 허락 — 일의 스레드에서 도는 담당에게는 실리고, 다른 스레드에서 따로 시킨 담당에게는 실리지 않는다.
    let (head, _, side, news) = x.news_from_elsewhere(&second, &x.a, &x.a).await;
    let home = x.mandate_of(&head).await;
    let l = x.lease(&news).await;
    let (card, req) = x.card_in(&x.bot, &x.ch, &news, &side, "tool").await;
    x.end(&l).await;
    x.pick_option(&base, &x.a, &card, "approve_mandate").await;
    let want = [(home.clone().unwrap(), "tool".to_owned())];
    assert_eq!(x.lines_of(&req).await, want);
    for (root, want) in [(&head, vec![RULE.to_owned()]), (&side, vec![])] {
        let m = x.say(&x.a, Some(root), "@aw-second go").await;
        let l = x.lease_of(&second, &m).await;
        assert_eq!(x.rules(&second, &m).await, want);
        x.end(&l).await;
    }
}

/// 일이 닿는 위임장이 없거나 다른 채널의 것이면 위임장 없는 카드를 세운다. 일이 없는 턴의 카드는 임대의 위임장에 적는다.
#[tokio::test]
async fn a_card_without_a_reachable_mandate_offers_no_line() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let second = x.agent_named("aw-second").await;
    let bare = async |card: &str, req: &str, what: &str| {
        assert_eq!(x.asked_on(req).await, None, "{what}");
        let m = x.meta(card).await;
        let o = options(&m);
        assert!(
            !o.contains(&"approve_turn") && !o.contains(&"approve_mandate"),
            "{what} {o:?}"
        );
    };
    // 아직 7일이 안 됐으면 그 일의 위임장에 그대로 적는다.
    let (head, _, side, news) = x.news_from_elsewhere(&second, &x.a, &x.a).await;
    let l = x.lease(&news).await;
    x.run(
        "update mandate set last_activity_at = now() - interval '6 days', created_at = now() - interval '9 days' where root_message_id = $1::uuid",
        &[&head],
    )
    .await;
    for kind in ["tool", "command"] {
        let (card, req) = x.card_in(&x.bot, &x.ch, &news, &side, kind).await;
        assert_eq!(x.asked_on(&req).await, x.mandate_of(&head).await, "{kind}");
        let has = options(&x.meta(&card).await).contains(&"approve_turn");
        assert_eq!(has, kind == "tool", "{kind}");
    }
    x.end(&l).await;
    x.run(
        "update permission_request set status = 'denied' where status = 'pending'",
        &[],
    )
    .await;
    for (what, sql) in [
        (
            "ended",
            "update mandate set ended_at = now(), end_reason = 'owner' where root_message_id = (select source_message_id from auth_work where id = $1::uuid)",
        ),
        (
            "stopped",
            "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, canceled_via = 'turn_stop' where id = $1::uuid",
        ),
        (
            "idle",
            "update mandate set last_activity_at = now() - interval '8 days', created_at = now() - interval '9 days' \
              where root_message_id = (select source_message_id from auth_work where id = $1::uuid)",
        ),
    ] {
        let (_, root, side, news) = x.news_from_elsewhere(&second, &x.a, &x.a).await;
        let l = x.lease(&news).await;
        x.run(sql, &[&root]).await;
        for kind in ["tool", "command"] {
            let (card, req) = x.card_in(&x.bot, &x.ch, &news, &side, kind).await;
            bare(&card, &req, what).await;
        }
        x.end(&l).await;
    }

    let (head, _, _) = x.started(&x.a, None).await;
    let far: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('aw-far', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let far_head: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
    )
    .bind(&far)
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let given = x
        .call(&x.bot, Some(&head), &far, &far_head, "aw-second", "report")
        .await;
    let l = x.lease_of(&second, &given).await;
    x.pin(&l, &head).await;
    let (card, req) = x.card_in(&second, &far, &given, &far_head, "tool").await;
    bare(&card, &req, "far").await;

    let post = x.automation_post("aw-bot").await;
    x.lease(&post).await;
    let (_, req) = x.card_in(&x.bot, &x.ch, &post, &post, "tool").await;
    let on = x.asked_on(&req).await;
    assert!(on.is_some());
    assert_eq!(on, x.mandate_of(&post).await);
}

/// 단계로 정하는 에이전트에서 소유자가 아닌 사람이 준 명령 승인은 **그 사람이 시킨 일**에만 통한다 — 깨운 글을 낳은 사람이 누구든. 「이미
/// 허가됨」, 실행 직전의 판정, 임대에 묶인 승인의 상태가 모두 같은 답이다. 소유자가 준 승인은 어느 일에서나 쓴다.
#[tokio::test]
async fn a_command_approval_follows_who_asked_for_the_work() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    x.staged("on").await;
    let second = x.agent_named("aw-second").await;
    let (a, b) = (x.a.0.id.clone(), x.b.0.id.clone());
    for who in [&x.bot.id, &second.id] {
        x.run(
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage) values ($1::uuid, 'person', $2::uuid, 3)",
            &[who, &b],
        )
        .await;
    }
    let files = json!([{ "path": CARD_FILE, "sha256": "a".repeat(64) }]).to_string();
    for (lead, caller) in [(&x.a, &x.b), (&x.b, &x.a), (&x.b, &x.b)] {
        let what = format!("lead={} caller={}", lead.0.handle, caller.0.handle);
        let (_, _, side, news) = x.news_from_elsewhere(&second, lead, caller).await;
        let l = x.lease(&news).await;
        for by in [&a, &b] {
            let want = *by == a || *by == lead.0.id;
            // 스레드의 승인.
            x.run(
                "insert into command_grant(agent_id, channel_id, thread_root_id, command, single_use, expires_at, granted_by, file_digests) \
                 values ($1::uuid, $2::uuid, $3::uuid, $4, false, now() + interval '1 hour', $5::uuid, $6::jsonb)",
                &[&x.bot.id, &x.ch, &side, CARD_CMD, by, &files],
            )
            .await;
            let args = json!({ "channelId": x.ch, "threadRootId": side, "kind": "command", "command": CARD_CMD, "reason": "r" });
            let out = harkroom_server::core::mcp::permission_request::accept(
                &x.pool,
                Some(&x.st),
                &x.bot,
                &args,
                (Some(&news), None, Some(&x.operator)),
                &harkroom_server::core::permission_command::Header::Digests(vec![
                    harkroom_server::core::permission_command::Digest {
                        path: CARD_FILE.into(),
                        sha256: "a".repeat(64),
                        size: 1,
                        preview: None,
                    },
                ]),
                None,
            )
            .await
            .expect("no answer");
            assert_eq!(out.contains("alreadyGranted"), want, "{what} by={by}");
            assert_eq!(
                x.operator_asks(&l, None).await["allow"],
                json!(want),
                "{what} by={by}"
            );
            // 임대에 묶인 승인.
            x.run(
                "delete from command_grant where agent_id = $1::uuid",
                &[&x.bot.id],
            )
            .await;
            x.run(
                "delete from permission_request where agent_id = $1::uuid",
                &[&x.bot.id],
            )
            .await;
            let (_, req) = x.card_in(&x.bot, &x.ch, &news, &side, "command").await;
            x.run(
                "update permission_request set status = 'approved_once', origin_lease_id = $2::uuid where id = $1::uuid",
                &[&req, &l],
            )
            .await;
            x.run(
                "insert into command_grant(agent_id, channel_id, thread_root_id, command, single_use, expires_at, granted_by, file_digests, request_id, lease_id) \
                 values ($1::uuid, $2::uuid, $3::uuid, $4, true, now() + interval '1 hour', $5::uuid, $6::jsonb, $7::uuid, $8::uuid)",
                &[&x.bot.id, &x.ch, &side, CARD_CMD, by, &files, &req, &l],
            )
            .await;
            assert_eq!(
                x.operator_asks(&l, Some(&req)).await["state"],
                json!(if want { "granted" } else { "used" }),
                "{what} by={by}"
            );
            x.run(
                "delete from command_grant where agent_id = $1::uuid",
                &[&x.bot.id],
            )
            .await;
            x.run(
                "delete from permission_request where agent_id = $1::uuid",
                &[&x.bot.id],
            )
            .await;
        }
        x.end(&l).await;
    }
}

/// 누름 줄이 온전하지 않으면 싣지 않는다 — 누른 사람이 꺼지거나 지워짐, 사람이 아님, 글쓴이와 적힌 시킨 사람이 다름, 다른 에이전트의 그림,
/// 지운 줄, 사람 글에 같은 meta 가 있음, 읽기 실패.
#[tokio::test]
async fn a_press_line_must_be_whole() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    let base = x.press_base().await;
    let judge = PgPool::connect(&std::env::var("HARKROOM_TEST_DATABASE_URL").unwrap())
        .await
        .unwrap();
    harkroom_server::core::tool_work_judge::enable(judge.clone());
    x.channel_grant(&x.bot).await;
    const ACCOUNT_BACK: &str = "update account set disabled_at = null, deleted_at = null, kind = 'human' \
         where id = (select author_id from message where id = $1::uuid)";
    for (what, sql) in [
        (
            "disabled",
            "update account set disabled_at = now() where id = (select author_id from message where id = $1::uuid)",
        ),
        (
            "deleted",
            "update account set deleted_at = now() where id = (select author_id from message where id = $1::uuid)",
        ),
        (
            "other principal",
            "update message set principal_account_id = (select id from account where handle = 'aw-a') where id = $1::uuid",
        ),
        (
            "no principal",
            "update message set principal_account_id = null where id = $1::uuid",
        ),
        (
            "an agent's line",
            "update message set author_id = a.id, principal_account_id = a.id from account a where a.handle = 'aw-second' and message.id = $1::uuid",
        ),
        (
            "other agent",
            "update message set meta = replace(meta::text, (select id::text from account where handle = 'aw-bot'), \
               (select id::text from account where handle = 'aw-second'))::jsonb where id = $1::uuid",
        ),
        (
            "no agent",
            "update message set meta = meta #- '{uiAction,agentId}' #- '{uiCheck,agentId}' where id = $1::uuid",
        ),
        (
            "line deleted",
            "update message set deleted_at = now() where id = $1::uuid",
        ),
        (
            "a person's post",
            "update message set kind = 'user' where id = $1::uuid",
        ),
    ] {
        for check in [false, true] {
            let head = x.say(&x.a, None, "a thread").await;
            let line = x.pressed(&base, &x.b, &head, check).await;
            let l = x.lease(&line).await;
            assert!(x.granted(&x.bot, &line).await, "{what}");
            x.run(sql, &[&line]).await;
            assert!(!x.granted(&x.bot, &line).await, "{what} check={check}");
            if matches!(what, "disabled" | "deleted") {
                x.run(ACCOUNT_BACK, &[&line]).await;
            }
            x.end(&l).await;
        }
    }
    let head = x.say(&x.a, None, "a thread").await;
    let line = x.pressed(&base, &x.a, &head, false).await;
    x.lease(&line).await;
    assert!(x.granted(&x.bot, &line).await);
    judge.close().await;
    assert!(!x.granted(&x.bot, &line).await);
}

/// 허가를 시킨 사람별로 가르면(`HARKROOM_GRANT_PRINCIPAL`) 누른 턴에는 **누른 사람의 줄만** 실린다. 임대에 적힌 다른 사람은 보지 않고,
/// 누름 줄이 온전하지 않으면 모름이다.
#[tokio::test]
async fn a_pressed_turn_carries_only_the_pressers_grants() {
    use harkroom_server::core::{grant_key, switches};
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    let base = x.press_base().await;
    assert_eq!(
        harkroom_server::write::missing_in(&x.pool, &grant_key::asker_privileges(), &[])
            .await
            .unwrap(),
        Vec::<String>::new()
    );
    assert!(grant_key::check(&x.pool, &x.pool).await.unwrap().is_empty());
    x.run(
        "insert into switch_value (key, scope, value) values ('HARKROOM_GRANT_PRINCIPAL', 'all', 'on')",
        &[],
    )
    .await;
    switches::reload(&x.pool).await.unwrap();
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    const OF_A: &str = "Bash(git log:*)";
    const OF_B: &str = "Bash(git show:*)";
    for (who, rule) in [(&x.a, OF_A), (&x.b, OF_B)] {
        x.run(
            "insert into account_grant(account_id, capability, scope, granted_by, expires_at, allow_agent_cause, principal_id) \
             values ($1::uuid, 'tool.allow', $2, $3::uuid, now() + interval '7 days', false, $4::uuid)",
            &[
                &x.bot.id,
                &format!("tool:{}:{rule}", x.ch),
                &x.a.0.id,
                &who.0.id,
            ],
        )
        .await;
    }
    for check in [false, true] {
        for (who, other, rule) in [(&x.a, &x.b, OF_A), (&x.b, &x.a, OF_B)] {
            let head = x.say(&x.a, None, "a thread").await;
            let line = x.pressed(&base, who, &head, check).await;
            let l = x.lease(&line).await;
            x.run(
                "update secret_turn_lease set principal_account_id = $2::uuid where id = $1::uuid",
                &[&l, &other.0.id],
            )
            .await;
            assert_eq!(x.rules(&x.bot, &line).await, [rule], "check={check}");
            x.run(
                "update message set principal_account_id = null where id = $1::uuid",
                &[&line],
            )
            .await;
            assert!(x.rules(&x.bot, &line).await.is_empty(), "check={check}");
            x.end(&l).await;
        }
    }
}

/// 7일 머지 허가와 시킨 사람(`core::grant_key`) 도우미.
impl World {
    async fn set(&self, key: &str, v: &str) {
        self.run(
            "insert into switch_value (key, scope, value) values ($1, 'all', $2) \
             on conflict (key, scope) do update set value = excluded.value",
            &[key, v],
        )
        .await;
        harkroom_server::core::switches::reload(&self.pool)
            .await
            .unwrap();
    }

    async fn keyed(&self, v: &str) {
        let missing = harkroom_server::core::grant_key::check(&self.pool, &self.pool)
            .await
            .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        self.set("HARKROOM_GRANT_PRINCIPAL", v).await;
    }

    async fn staged(&self, v: &str) {
        let missing = harkroom_server::core::decide_stage::check(&self.pool, &self.pool)
            .await
            .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        self.set("HARKROOM_DECIDE_STAGE", v).await;
    }

    /// 머지 허가를 `by` 가 준, `principal` 에게 묶인 7일 줄 하나로 바꾼다.
    async fn only_week(&self, by: &str, principal: &str) {
        self.run(
            "delete from account_grant where account_id = $1::uuid",
            &[&self.bot.id],
        )
        .await;
        self.run(
            "insert into account_grant (account_id, capability, scope, granted_by, expires_at, principal_id) \
             values ($1::uuid, 'repo.merge', 'repo:o/r', $2::uuid, now() + interval '7 days', $3::uuid)",
            &[&self.bot.id, by, principal],
        )
        .await;
    }

    /// B 가 연 스레드에서 B 가 시킨 턴 — 그 스레드에는 B 가 맡긴 위임장이 있다.
    async fn started_by_b(&self) -> (String, String) {
        let head = self.say(&self.b, None, "hello").await;
        self.run(
            "insert into mandate (owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid)",
            &[&self.a.0.id, &self.b.0.id, &head, &self.ch],
        )
        .await;
        let (m, _, l) = self.started(&self.b, Some(&head)).await;
        (m, l)
    }

    /// 이 임대로 머지가 되나, PR 상태를 읽을 수 있나.
    async fn opens(&self, lease: &str) -> (bool, bool) {
        let merge = self.merges(&self.bot, lease).await.0 == 200;
        let read = harkroom_server::core::pr_status_checks::check(
            &self.pool,
            &self.bot.id,
            &self.operator,
            lease,
            "aw-lease-token",
            "o/r",
            7,
        )
        .await
        .unwrap()
        .is_ok();
        (merge, read)
    }

    async fn askers(&self) -> Vec<String> {
        sqlx::query_scalar(
            "select principal_id::text from account_grant where account_id = $1::uuid and capability = 'repo.merge' order by 1",
        )
        .bind(&self.bot.id)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
}

/// 누른 사람은 도구 허가의 시킨 사람일 뿐이다 — 머지 허가를 읽거나 요청·카드에 적을 때는 모름이고, 누른 사람의 7일 머지 허가도 그 턴에
/// 통하지 않는다. 같은 사람이 글로 시킨 턴은 두 갈래 모두 그 사람이다.
#[tokio::test]
async fn a_press_names_no_asker_for_merges() {
    use harkroom_server::core::grant_key::{Kind, merge_asker, stamp_request_sql, turn_principal};
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    let base = x.press_base().await;
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    x.keyed("on").await;
    let a = x.a.0.id.clone();
    x.only_week(&a, &a).await;
    let askers = async |cause: &str| {
        let mut got = Vec::new();
        for (kind, name) in [(Kind::Tool, "tool"), (Kind::Merge, "merge")] {
            let read = turn_principal(&x.pool, kind, &x.bot.id, Some(cause), Some(&x.operator))
                .await
                .unwrap();
            let req: String = sqlx::query_scalar(
                "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at) \
                 values ($1::uuid, $3, 'repo:o/r', 'r', $2::uuid, gen_random_uuid(), now() + interval '1 hour') returning id::text",
            )
            .bind(&x.bot.id)
            .bind(&x.ch)
            .bind(name)
            .fetch_one(&x.pool)
            .await
            .unwrap();
            x.run(
                stamp_request_sql(kind),
                &[&req, &x.bot.id, cause, &x.operator],
            )
            .await;
            let wrote: Option<String> = sqlx::query_scalar(
                "with gone as (delete from permission_request where id = $1::uuid returning principal_account_id) \
                 select principal_account_id::text from gone",
            )
            .bind(&req)
            .fetch_one(&x.pool)
            .await
            .unwrap();
            assert_eq!(read, wrote, "{name}");
            got.push(read);
        }
        got
    };
    let (head, _, l) = x.started(&x.a, None).await;
    assert_eq!(askers(&head).await, [Some(a.clone()), Some(a.clone())]);
    assert_eq!(x.opens(&l).await, (true, true));
    x.end(&l).await;
    for check in [false, true] {
        let line = x.pressed(&base, &x.a, &head, check).await;
        let l = x.lease(&line).await;
        assert_eq!(
            askers(&line).await,
            [Some(a.clone()), None],
            "check={check}"
        );
        assert_eq!(merge_asker(&x.pool, &l, &x.bot.id).await.unwrap(), None);
        assert_eq!(x.opens(&l).await, (false, false), "check={check}");
        let (card, _) = x.refused_card(&x.bot, &x.ch, &head, &line, &l).await;
        assert_eq!(
            x.meta(&card).await["permissionRequest"]["askerAccountId"],
            Value::Null
        );
        x.end(&l).await;
    }
}

const NOBODY: &str = "00000000-0000-0000-0000-000000000000";

/// 켜면 7일 머지 허가는 적힌 사람이 시킨 일에만 통한다. 소유자가 아닌 사람이 준 것은 단계로 정하는 에이전트에서, 지금 3단계인 그 사람의
/// 일에만 통한다.
#[tokio::test]
async fn a_week_of_merges_works_for_the_asker_it_names() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    x.keyed("on").await;
    let (_, _, la) = x.started(&x.a, None).await;
    let (_, lb) = x.started_by_b().await;
    let (a, b) = (x.a.0.id.as_str(), x.b.0.id.as_str());
    for (by, who, for_a, for_b) in [
        (a, a, true, false),
        (a, b, false, true),
        (a, NOBODY, false, false),
        (b, a, false, false),
        (b, b, false, false),
    ] {
        x.only_week(by, who).await;
        let at = format!("by {} for {who}", if by == a { "owner" } else { "user" });
        assert_eq!(x.opens(&la).await.0, for_a, "owner's work: {at}");
        assert_eq!(x.opens(&lb).await.0, for_b, "user's work: {at}");
        if by == a {
            assert_eq!(x.opens(&la).await.1, for_a, "owner's read: {at}");
            assert_eq!(x.opens(&lb).await.1, for_b, "user's read: {at}");
        }
    }

    x.staged("on").await;
    for stage in ["1", "2", "3"] {
        x.run(
            "delete from agent_use_grant where agent_id = $1::uuid",
            &[&x.bot.id],
        )
        .await;
        x.run(
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage) values ($1::uuid, 'person', $2::uuid, $3::smallint)",
            &[&x.bot.id, b, stage],
        )
        .await;
        let open = stage == "3";
        x.only_week(b, b).await;
        assert_eq!(x.opens(&la).await, (false, false), "stage {stage}");
        assert_eq!(x.opens(&lb).await, (open, open), "stage {stage}");
        x.only_week(b, a).await;
        assert_eq!(x.opens(&la).await, (false, false), "stage {stage}");
        assert_eq!(x.opens(&lb).await, (false, false), "stage {stage}");
        x.only_week(a, b).await;
        assert_eq!(x.opens(&lb).await, (true, true), "stage {stage}");
    }

    // 임대에 적힌 사람이 아니라 일을 시킨 사람으로 본다. 일이 없으면 아무 줄도 맞지 않는다.
    x.only_week(a, a).await;
    x.run(
        "update secret_turn_lease set principal_account_id = $2::uuid where id = $1::uuid",
        &[&la, b],
    )
    .await;
    assert_eq!(x.opens(&la).await, (true, true));
    x.run(
        "update secret_turn_lease set auth_work_id = null, principal_account_id = $2::uuid where id = $1::uuid",
        &[&la, a],
    )
    .await;
    assert_eq!(x.opens(&la).await, (false, false));
}

/// 단계로 정하는 에이전트에서 머지의 1회 승인과 위임장 줄은 준 사람이 시킨 **일**에 통한다 — 임대의 칸에 누가 적혀 있든 같다. 소유자가 준
/// 것은 어느 일에서나 통한다.
#[tokio::test]
async fn merge_approvals_and_lines_follow_the_work() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    x.staged("on").await;
    let (head, _, la) = x.started(&x.a, None).await;
    let (mb, lb) = x.started_by_b().await;
    let side = cause_root(&x, &mb).await;
    let (a, b) = (x.a.0.id.as_str(), x.b.0.id.as_str());
    x.run(
        "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage) values ($1::uuid, 'person', $2::uuid, 3)",
        &[&x.bot.id, b],
    )
    .await;
    // 1회 승인을 쓰는 길은 이 시험의 판정에 없어, 답이 비는 것으로 승인을 찾았음을 안다.
    let answer = async |lease: &str| -> Option<u16> {
        x.run(
            "update secret_turn_lease set token_hash = $2 where id = $1::uuid",
            &[lease, &harkroom_server::auth::hash_token("aw-lease-token")],
        )
        .await;
        let o = json!({ "leaseId": lease, "token": "aw-lease-token", "repo": "o/r", "number": 7, "headSha": HEAD });
        harkroom_server::core::merge_checks::decide_with_all_pools(
            &x.pool,
            &x.bot.id,
            &x.operator,
            &o,
        )
        .await
        .unwrap()
        .map(|r| r.status().as_u16())
    };
    for (lease, root, asker) in [(&la, &head, a), (&lb, &side, b)] {
        for leased in [a, b, ""] {
            x.run(
                "update secret_turn_lease set principal_account_id = nullif($2, '')::uuid where id = $1::uuid",
                &[lease, leased],
            )
            .await;
            for by in [a, b] {
                let at = format!(
                    "work of {} · lease of {} · by {}",
                    asker == a,
                    leased == a,
                    by == a
                );
                let opens = by == a || by == asker;
                assert_eq!(answer(lease).await, Some(403), "{at}");
                x.approve_once(root, lease).await;
                x.run("update merge_approval set approved_by = $1::uuid", &[by])
                    .await;
                let want = if opens { None } else { Some(403) };
                assert_eq!(answer(lease).await, want, "approval: {at}");
                x.run("delete from merge_approval", &[]).await;

                x.open_line(root, "{}", "button").await;
                x.run("update mandate_line set granted_by = $1::uuid", &[by])
                    .await;
                let want = Some(if opens { 200 } else { 403 });
                assert_eq!(answer(lease).await, want, "line: {at}");
                x.run("delete from mandate_line", &[]).await;
            }
        }
    }
}

/// 꺼져 있으면 소유자가 준 7일 머지 허가는 누구에게 묶여 있든 지금처럼 소유자의 일에 통한다.
#[tokio::test]
async fn a_week_of_merges_is_unchanged_while_off() {
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    x.keyed("off").await;
    let (_, _, la) = x.started(&x.a, None).await;
    let (_, lb) = x.started_by_b().await;
    let (a, b) = (x.a.0.id.clone(), x.b.0.id.clone());
    x.grant(&x.bot).await;
    assert_eq!(x.askers().await, [NOBODY]);
    assert_eq!(x.opens(&la).await, (true, true));
    assert_eq!(x.opens(&lb).await, (false, true));
    for who in [&a, &b] {
        x.only_week(&a, who).await;
        assert_eq!(x.opens(&la).await, (true, true));
        assert_eq!(x.opens(&lb).await, (false, true));
    }
    x.only_week(&b, &b).await;
    assert!(!x.opens(&la).await.0);
    assert!(!x.opens(&lb).await.0);
}

/// 머지 요청과 카드에 시킨 사람을 적고, 승인하면 그 사람의 줄이 선다. 다른 사람의 기다리는 카드는 대체하지도 가리키지도 않는다.
#[tokio::test]
async fn a_merge_card_names_its_asker_and_the_week_follows() {
    use harkroom_server::core::decide_approve::{approve_pool, check_mandate_core};
    use harkroom_server::core::mcp::permission_request::accept;
    let Some(x) = world().await else { return };
    assert!(check_mandate_core(&x.pool).await);
    assert!(approve_pool(&x.pool).await.is_some());
    harkroom_server::core::decide_owner_notice::set_owner_notice_core(true);
    assert!(harkroom_server::core::decide_merge_once::check_merge_once_core(&x.pool).await);
    x.keyed("on").await;
    let (head, _, la) = x.started(&x.a, None).await;
    let (mb, _, lb) = x.started(&x.b, Some(&head)).await;
    let (a, b) = (x.a.0.id.clone(), x.b.0.id.clone());
    let mut reqs = Vec::new();
    for (cause, lease, who) in [(&head, &la, &a), (&mb, &lb, &b)] {
        let (card, req) = x.refused_card(&x.bot, &x.ch, &head, cause, lease).await;
        assert_eq!(
            x.meta(&card).await["permissionRequest"]["askerAccountId"],
            json!(who)
        );
        reqs.push(req);
    }
    let ask = async |cause: &str| {
        let args = json!({ "channelId": x.ch, "threadRootId": head, "kind": "merge", "repo": "o/r", "reason": "r" });
        let out = accept(
            &x.pool,
            Some(&x.st),
            &x.bot,
            &args,
            (Some(cause), None, Some(&x.operator)),
            &harkroom_server::core::permission_command::Header::Absent,
            None,
        )
        .await
        .expect("no answer");
        let v: Value = serde_json::from_str(&out).unwrap();
        serde_json::from_str::<Value>(v["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    // 이미 기다리는 제 카드를 가리킨다.
    assert_eq!(ask(&head).await["requestId"], json!(reqs[0]));
    assert_eq!(ask(&mb).await["requestId"], json!(reqs[1]));
    let mut both = vec![a.clone(), b.clone()];
    both.sort();
    assert_eq!(x.press(&x.bot, &reqs[1], &a, "approve").await, "granted");
    assert_eq!(x.askers().await, [b.as_str()]);
    assert_eq!(ask(&mb).await["alreadyGranted"], json!(true));
    assert_eq!(ask(&head).await["requestId"], json!(reqs[0]));
    assert_eq!(x.press(&x.bot, &reqs[0], &a, "approve").await, "granted");
    assert_eq!(x.askers().await, both);
    assert_eq!(ask(&head).await["alreadyGranted"], json!(true));
}

/// 옛 거절 카드의 [7일 주기]도 거절된 그 머지를 시킨 사람의 줄을 쓴다. 꺼져 있으면 적지 않는다.
#[tokio::test]
async fn the_week_from_a_refusal_names_the_asker_of_that_merge() {
    use axum::extract::{Path, State};
    use harkroom_server::auth::{Auth, RequireAccount, Via};
    let Some(x) = world().await else { return };
    let (head, _, la) = x.started(&x.a, None).await;
    let (_, _, lb) = x.started(&x.b, Some(&head)).await;
    let gone = "11111111-1111-4111-8111-111111111111".to_owned();
    for (on, lease, want) in [
        ("on", &la, x.a.0.id.as_str()),
        ("on", &lb, x.b.0.id.as_str()),
        ("on", &gone, NOBODY),
        ("off", &lb, NOBODY),
    ] {
        x.keyed(on).await;
        x.run(
            "delete from account_grant where account_id = $1::uuid",
            &[&x.bot.id],
        )
        .await;
        let denial: String = sqlx::query_scalar(
            "insert into merge_denial(agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, expires_at, reason) \
             values ($1::uuid, 'repo:o/r', 7, $2, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour', 'not_granted') returning id::text",
        )
        .bind(&x.bot.id)
        .bind(HEAD)
        .bind(&x.ch)
        .bind(&head)
        .bind(lease)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        let auth = Auth {
            account: Some(x.a.0.clone()),
            via: Some(Via::Session),
            ..Default::default()
        };
        let r = harkroom_server::core::merge_denial_grant::grant_route(
            State(std::sync::Arc::new(x.pool.clone())),
            RequireAccount(x.a.0.clone(), auth),
            Path((x.bot.id.clone(), denial)),
            axum::http::Request::post("/")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.status(), 200);
        assert_eq!(x.askers().await, [want], "{on}");
    }
}

/// 시킨 사람·단계의 권한이 없는 역할로 도는 서버: 두 스위치를 켜면 7일 도구·머지 허가는 누구의 일에도 통하지 않고 새로 서지도 않는다.
/// 소유자의 1회는 되고 소유자가 아닌 사람의 1회는 되지 않는다. 권한이 생기면 다시 띄우지 않아도 켜진다.
#[tokio::test]
async fn approvals_wait_for_the_principal_and_stage_checks() {
    use axum::extract::{Path, State};
    use harkroom_server::auth::{Auth, RequireAccount, Via};
    use harkroom_server::core::mcp::{permission_request::accept, pr_watch};
    use harkroom_server::core::permission_command::Header;
    use harkroom_server::core::readiness::Gate;
    use harkroom_server::core::{decide_stage, grant_key};
    let Some(x) = world().await else { return };
    x.switch_on().await;
    let role = format!("no_asker_{}", std::process::id());
    let run = async |q: String| {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&x.pool)
            .await
            .unwrap();
    };
    for q in [
        format!("create role {role} login password 'x'"),
        format!("grant all on all tables in schema public to {role}"),
        format!("grant all on all sequences in schema public to {role}"),
        "revoke execute on all functions in schema public from public".to_owned(),
        format!("grant execute on all functions in schema public to {role}"),
        format!("revoke execute on function agent_use_relation(uuid, uuid, uuid) from {role}"),
    ] {
        run(q).await;
    }
    for (table, hidden) in [
        ("account_grant", "principal_id"),
        ("permission_request", "principal_account_id"),
    ] {
        let columns: String = sqlx::query_scalar(
            "select string_agg(quote_ident(attname), ', ') from pg_attribute where attrelid = $1::text::regclass \
                and attnum > 0 and not attisdropped and attname <> $2",
        )
        .bind(table)
        .bind(hidden)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        run(format!("revoke all on {table} from {role}")).await;
        run(format!(
            "grant select ({columns}), insert ({columns}), update ({columns}) on {table} to {role}"
        ))
        .await;
    }
    let opts = x.pool.connect_options().as_ref().clone();
    let narrow = PgPool::connect_with(opts.username(&role).password("x"))
        .await
        .unwrap();
    // 같은 세상을 그 역할로 본다.
    let y = World {
        pool: narrow.clone(),
        st: PostState {
            read: narrow.clone(),
            write: narrow.clone(),
            implicit_ok: true,
        },
        base: x.base.clone(),
        operator: x.operator.clone(),
        ch: x.ch.clone(),
        bot: x.bot.clone(),
        a: x.a.clone(),
        b: x.b.clone(),
    };
    let every = std::time::Duration::from_millis(100);
    grant_key::watch(narrow.clone(), narrow.clone(), every).await;
    decide_stage::watch(narrow.clone(), narrow.clone(), every).await;

    let (a, b) = (x.a.0.id.clone(), x.b.0.id.clone());
    let (head, _, la) = x.started(&x.a, None).await;
    let (cause, lb) = x.started_by_b().await;
    x.only_week(&a, grant_key::UNSET).await;
    x.channel_grant(&x.bot).await;
    let watches = async |root: &str, cause: &str, number: i64| {
        let args = json!({ "repo": "o/r", "number": number, "head": HEAD, "until": "checks",
            "channelId": x.ch, "threadRootId": root });
        let out = pr_watch::answer(&narrow, &x.bot, &args, Some(cause)).await;
        let out = out.expect("no answer");
        let refused = out.contains("not_granted");
        assert!(refused || !out.contains("isError\":true"), "{out}");
        !refused
    };
    let root = cause_root(&x, &cause).await;
    // 꺼져 있으면 소유자가 준 7일이 통한다.
    assert_eq!(y.opens(&la).await, (true, true));
    assert!(y.granted(&x.bot, &head).await && y.granted(&x.bot, &cause).await);
    assert!(watches(&head, &head, 1).await);

    assert!(
        harkroom_server::core::grant_place::prepare(&x.pool, &x.pool)
            .await
            .unwrap()
            .is_empty()
    );
    x.set("HARKROOM_JUDGE", "on").await;
    x.set("HARKROOM_GRANT_PRINCIPAL", "on").await;
    x.set("HARKROOM_DECIDE_STAGE", "on").await;
    assert_eq!(grant_key::gate(&x.bot.id), Gate::Waiting);
    assert_eq!(decide_stage::gate(&x.bot.id), Gate::Waiting);
    for (lease, m, root) in [(&la, &head, &head), (&lb, &cause, &root)] {
        assert_eq!(y.opens(lease).await, (false, false));
        assert!(y.rules(&x.bot, m).await.is_empty());
        assert!(!watches(root, m, 2).await);
    }
    let as_owner = || {
        let auth = Auth {
            account: Some(x.a.0.clone()),
            via: Some(Via::Session),
            ..Default::default()
        };
        RequireAccount(x.a.0.clone(), auth)
    };
    // 머지 거절 카드의 7일도 새로 서지 않고, 그 거절은 쓰인 것이 되지 않는다.
    let denial: String = sqlx::query_scalar(
        "insert into merge_denial(agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, expires_at, reason) \
         values ($1::uuid, 'repo:o/r', 8, $2, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour', 'not_granted') returning id::text",
    )
    .bind(&x.bot.id)
    .bind(HEAD)
    .bind(&x.ch)
    .bind(&head)
    .bind(&la)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let give = async || {
        harkroom_server::core::merge_denial_grant::grant_route(
            State(std::sync::Arc::new(x.pool.clone())),
            as_owner(),
            Path((x.bot.id.clone(), denial.clone())),
            axum::http::Request::post("/")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .status()
        .as_u16()
    };
    assert_eq!(give().await, 409);
    // 위임장의 줄 목록에도 통하지 않는 상시 줄은 없다.
    let mandate: String = sqlx::query_scalar(
        "select id::text from mandate where root_message_id = $1::uuid and ended_at is null",
    )
    .bind(&head)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let standing = async || {
        let r = harkroom_server::core::mandate_lines_read::list_lines(
            State(std::sync::Arc::new(narrow.clone())),
            as_owner(),
            Path(mandate.clone()),
        )
        .await;
        assert_eq!(r.status(), 200);
        let b = http_body_util::BodyExt::collect(r.into_body())
            .await
            .unwrap()
            .to_bytes();
        let v: Value = serde_json::from_slice(&b).unwrap();
        v["lines"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|l| l["via"] == "standing")
            .count()
    };
    assert_eq!(standing().await, 0);
    // 머지 1회: 소유자의 것만.
    x.approve_once(&root, &lb).await;
    x.run("update merge_approval set approved_by = $1::uuid", &[&b])
        .await;
    assert_eq!(y.merges(&x.bot, &lb).await.0, 403);
    x.run("update merge_approval set approved_by = $1::uuid", &[&a])
        .await;
    // 1회 승인을 쓰는 길은 이 시험의 판정에 없어, 답이 비는 것으로 승인을 찾았음을 안다.
    let o = json!({ "leaseId": lb, "token": "aw-lease-token", "repo": "o/r", "number": 7, "headSha": HEAD });
    let found = harkroom_server::core::merge_checks::decide_with_all_pools(
        &narrow,
        &x.bot.id,
        &x.operator,
        &o,
    )
    .await
    .unwrap();
    assert!(found.is_none());

    // B 가 시킨 턴이 청한 명령 — 카드에 7일이 없고, 소유자의 1회만 선다.
    let ask = async |(root, cause): (&str, &str), kind: &str, target: &str| -> String {
        let mut args =
            json!({ "channelId": x.ch, "threadRootId": root, "kind": kind, "reason": "r" });
        args[if kind == "command" { "command" } else { "rule" }] = json!(target);
        accept(
            &narrow,
            Some(&y.st),
            &x.bot,
            &args,
            (Some(cause), None, Some(&x.operator)),
            &Header::Absent,
            None,
        )
        .await
        .expect("no answer")
    };
    let last = async || -> (String, String) {
        sqlx::query_as(
            "select card_message_id::text, id::text from permission_request order by created_at desc limit 1",
        )
        .fetch_one(&x.pool)
        .await
        .unwrap()
    };
    let out = ask((&root, &cause), "command", "git status").await;
    let (card, req) = last().await;
    assert!(out.contains(&card), "{out}");
    let m = x.meta(&card).await;
    assert_eq!(options(&m), ["approve_once", "approve_turn", "deny"]);
    assert_eq!(
        m["permissionRequest"]["approval"]["noWeek"],
        "asker_unknown"
    );
    assert_ne!(
        y.press(&x.bot, &req, &a, "approve_exact_7d").await,
        "granted"
    );
    assert_ne!(y.press(&x.bot, &req, &b, "approve_once").await, "granted");
    assert_eq!(y.press(&x.bot, &req, &a, "approve_once").await, "granted");
    // 도구 규칙 — 이미 준 7일을 「이미 허가됨」이라 답하지 않는다. 위임장이 있는 턴의 카드에는 [이번 턴만]이 남고, 없으면 카드를 세우지 않는다.
    x.run(
        "update secret_turn_lease set mandate_id = null where id = $1::uuid",
        &[&lb],
    )
    .await;
    let out = ask((&root, &cause), "tool", RULE).await;
    assert!(out.contains("ask_exact_command"), "{out}");
    let out = ask((&head, &head), "tool", RULE).await;
    let (card, req) = last().await;
    assert!(out.contains(&card), "{out}");
    assert_eq!(options(&x.meta(&card).await), ["approve_turn", "deny"]);
    assert_ne!(y.press(&x.bot, &req, &a, "approve").await, "granted");
    assert_eq!(y.press(&x.bot, &req, &a, "approve_turn").await, "granted");
    assert_eq!(x.count("select count(*) from account_grant").await, 2);

    run(format!(
        "grant all on account_grant, permission_request to {role}"
    ))
    .await;
    run(format!(
        "grant execute on all functions in schema public to {role}"
    ))
    .await;
    for _ in 0..100 {
        if grant_key::gate(&x.bot.id) == Gate::Open && decide_stage::gate(&x.bot.id) == Gate::Open {
            break;
        }
        tokio::time::sleep(every).await;
    }
    assert_eq!(grant_key::gate(&x.bot.id), Gate::Open);
    assert_eq!(decide_stage::gate(&x.bot.id), Gate::Open);
    x.run("delete from merge_approval", &[]).await;
    x.only_week(&a, &a).await;
    assert_eq!(y.opens(&la).await, (true, true));
    assert_eq!(y.opens(&lb).await, (false, false));
    assert_eq!(standing().await, 1);
    assert_eq!(give().await, 200);
    narrow.close().await;
    run(format!("drop owned by {role}")).await;
    run(format!("drop role {role}")).await;
}

/// 그 글이 놓인 스레드의 머리.
async fn cause_root(x: &World, m: &str) -> String {
    sqlx::query_scalar("select coalesce(thread_root_id, id)::text from message where id = $1::uuid")
        .bind(m)
        .fetch_one(&x.pool)
        .await
        .unwrap()
}

/// 손으로 건 PR 감시도 건 사람의 허가로만 걸리고, 그 허가가 있는 동안만 소식을 받는다. 꺼져 있으면 누구의 줄이든 된다.
#[tokio::test]
async fn a_watch_follows_the_grant_of_who_armed_it() {
    use harkroom_server::core::mcp::pr_watch;
    use harkroom_server::core::pr_watch_status::{Status, report_status};
    let Some(x) = world().await else { return };
    harkroom_server::core::merge_work_judge::enable(x.pool.clone());
    let (head, _, _) = x.started(&x.a, None).await;
    let (a, b) = (x.a.0.id.clone(), x.b.0.id.clone());
    let arm = async |number: i64| {
        let args = json!({ "repo": "o/r", "number": number, "head": HEAD, "until": "checks",
            "channelId": x.ch, "threadRootId": head });
        let out = pr_watch::answer(&x.pool, &x.bot, &args, Some(&head))
            .await
            .expect("no answer");
        !out.contains("not_granted")
    };
    let heard = async |number: i64| {
        let id: String = sqlx::query_scalar("select id::text from pr_watch where number = $1::int")
            .bind(number as i32)
            .fetch_one(&x.pool)
            .await
            .unwrap();
        let status = Status {
            state: "OPEN".into(),
            head: HEAD.into(),
            ..Status::default()
        };
        report_status(&x.st, &x.bot.id, &id, &status)
            .await
            .unwrap()
            .is_ok()
    };
    x.keyed("on").await;
    x.only_week(&a, &b).await;
    assert!(!arm(1).await);
    x.only_week(&a, &a).await;
    assert!(arm(1).await);
    assert!(heard(1).await);
    x.only_week(&a, &b).await;
    assert!(!heard(1).await);
    x.keyed("off").await;
    assert!(heard(1).await);
    assert!(arm(2).await);
}

/// 머지가 일로 판정되는 서버의 머지 카드 — `decide-check` 의 `card.options` 는 실제로 누른 결과와 같고, 옛 7일 선택지 셋은 소유자에게도
/// 3단계인 사람에게도 나오지 않는다. 표지 없는 옛 카드도 그렇다.
#[tokio::test]
async fn the_merge_card_offers_what_a_press_does() {
    use harkroom_server::core::decide_approve::{ApproveArgs, ApproveOutcome, decide_approve};
    use harkroom_server::core::decide_core::{DenyArgs, DenyOutcome, decide_deny};
    use harkroom_server::core::decide_merge_once::{check_merge_once_core, once_from_card};
    const OLD: [&str; 3] = ["approve", "approve_mandate", "approve_new_mandate"];
    let Some(x) = world().await else { return };
    x.switch_on().await;
    assert!(check_merge_once_core(&x.pool).await);
    x.staged("on").await;
    let r = harkroom_server::core::decide_check::routes(
        x.pool.clone(),
        harkroom_server::auth::AuthPools {
            read: x.pool.clone(),
            write: Some(x.pool.clone()),
        },
        std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let base = format!("http://{}", common::serve(r.router).await);
    let mut done = std::collections::BTreeSet::new();
    for stage in ["2", "3"] {
        x.run(
            "delete from agent_use_grant where agent_id = $1::uuid",
            &[&x.bot.id],
        )
        .await;
        x.run(
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage) values ($1::uuid, 'person', $2::uuid, $3::smallint)",
            &[&x.bot.id, &x.b.0.id, stage],
        )
        .await;
        for asker in [&x.a, &x.b] {
            for marked in [true, false] {
                for who in [&x.a, &x.b] {
                    for option in OLD
                        .into_iter()
                        .chain(["approve_work", "approve_once", "deny"])
                    {
                        let (head, _, l) = x.started(asker, None).await;
                        let (card, req) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
                        if marked {
                            assert_eq!(options(&x.meta(&card).await), ["approve_work", "deny"]);
                        }
                        let all: Vec<Value> = OLD
                            .into_iter()
                            .chain(["approve_work", "deny"])
                            .map(|o| json!({ "id": o, "label": o }))
                            .collect();
                        x.run(
                            "update message set meta = jsonb_set(meta, '{ask,options}', $2::jsonb) where id = $1::uuid",
                            &[&card, &Value::from(all).to_string()],
                        )
                        .await;
                        if !marked {
                            x.run(
                                "update message set meta = meta #- '{permissionRequest,work}' where id = $1::uuid",
                                &[&card],
                            )
                            .await;
                        }
                        let (s, _, b) = common::send(
                            &base,
                            axum::http::Method::GET,
                            &format!(
                                "/agents/{}/decide-check?channelId={}&requestId={req}",
                                x.bot.id, x.ch
                            ),
                            &[("authorization", who.1.as_str())],
                            "",
                        )
                        .await;
                        assert_eq!(s.as_u16(), 200, "{b}");
                        let seen: Value = serde_json::from_str(&b).unwrap();
                        let shown: Vec<&str> = seen["card"]["options"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|o| o.as_str().unwrap())
                            .collect();
                        let at = format!(
                            "stage {stage} asker {} marked {marked} who {} {option}: {b}",
                            asker.0.handle, who.0.handle
                        );
                        assert!(!shown.iter().any(|o| OLD.contains(o)), "{at}");
                        let once = once_from_card(&x.meta(&card).await);
                        assert!(once.is_some(), "{at}");
                        let once = once.as_ref().filter(|_| option == "approve_once");
                        let (agent_id, request_id, actor_id) =
                            (x.bot.id.as_str(), req.as_str(), who.0.id.as_str());
                        let ok = if option == "deny" {
                            let args = DenyArgs {
                                agent_id,
                                request_id,
                                actor_id,
                                bundle_message_id: None,
                                mirror_message_id: None,
                                chat: None,
                            };
                            let out = decide_deny(&x.pool, args).await.unwrap();
                            matches!(out, DenyOutcome::Denied { .. })
                        } else {
                            let args = ApproveArgs {
                                agent_id,
                                request_id,
                                actor_id,
                                option,
                                has_once: once.is_some(),
                                once,
                                bundle_message_id: None,
                                mirror_message_id: None,
                                chat: None,
                            };
                            let out = decide_approve(&x.pool, args).await.unwrap();
                            matches!(out, ApproveOutcome::Granted { .. })
                        };
                        assert_eq!(shown.contains(&option), ok, "{at}");
                        if ok {
                            done.insert((who.0.handle.clone(), option));
                        }
                        x.end(&l).await;
                    }
                }
            }
        }
    }
    let want: std::collections::BTreeSet<_> = ["aw-a", "aw-b"]
        .into_iter()
        .flat_map(|w| ["approve_once", "approve_work", "deny"].map(|o| (w.to_owned(), o)))
        .collect();
    assert_eq!(done, want);
}

/// 러너는 허락을 읽은 **다음에** 임대를 받는다(`harkroom-runner::mention_body::run_body`). 그 차례 그대로 불러도 채널 허가와 위임장 줄이
/// 저마다 실린다.
#[tokio::test]
async fn rules_are_read_before_the_lease() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());

    let lined = x.say(&x.a, None, "@aw-bot go").await;
    x.tool_line(&lined, "{}", "").await;
    let line = x.rules(&x.bot, &lined).await;
    let l = x.lease(&lined).await;
    let line_after = x.rules(&x.bot, &lined).await;
    x.end(&l).await;

    let plain = x.say(&x.a, None, "@aw-bot go").await;
    x.channel_grant(&x.bot).await;
    let grant = x.granted(&x.bot, &plain).await;
    let l = x.lease(&plain).await;
    let grant_after = x.granted(&x.bot, &plain).await;
    x.end(&l).await;

    assert_eq!((line_after, grant_after), (vec![RULE.to_owned()], true));
    assert_eq!((line, grant), (vec![RULE.to_owned()], true));
}

/// 위임장 줄의 규칙 — 채널 허가([`RULE`])와 가른다.
const LINE: &str = "Bash(git log:*)";

impl World {
    /// A 가 시킨, 위임장 줄과 채널 허가가 모두 걸린 부름.
    async fn both(&self) -> String {
        let m = self.say(&self.a, None, "@aw-bot go").await;
        let line = self.tool_line(&m, "{}", "").await;
        self.run(
            "update mandate_line set scope = 'Bash(git log:*)' where id = $1::uuid",
            &[&line],
        )
        .await;
        m
    }

    /// 실리는 규칙과 값의 출처.
    async fn seen_from(&self, who: &Account, cause: &str, ch: &str) -> (Vec<String>, &'static str) {
        let v = self.allows(who, cause, ch).await;
        let r = harkroom_server::core::tool_work_judge::read(
            harkroom_server::core::tool_work_judge::Turn {
                agent: &who.id,
                operator: &self.operator,
                channel: ch,
                cause: Some(cause),
            },
        )
        .await
        .unwrap();
        (serde_json::from_value(v["rules"].clone()).unwrap(), r.basis)
    }
}

/// 임대 전에 읽을 때, 임대를 내주지 않을 부름에는 아무것도 싣지 않는다. 내줄 부름에는 임대 뒤와 같은 것을 싣는다([`World::issued`]).
#[tokio::test]
async fn rules_before_the_lease_follow_whether_it_would_be_given() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    x.channel_grant(&x.bot).await;
    let second = x.agent_named("aw-second").await;
    x.channel_grant(&second).await;
    let other: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'aw2', md5(random()::text)) returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let all = vec![LINE.to_owned(), RULE.to_owned()];
    let grant = vec![RULE.to_owned()];
    let none: Vec<String> = vec![];
    let see = async |m: &str| x.seen_from(&x.bot, m, &x.ch).await;
    let expire = "update secret_turn_lease set created_at = now() - interval '2 hours', last_renewed_at = now() - interval '1 hour', \
         expires_at = now() - interval '1 minute' where cause_message_id = $1::uuid and ended_at is null";

    // 앞 임대가 없다.
    let m = x.both().await;
    assert_eq!(see(&m).await, (all.clone(), "foreseen"));
    assert_eq!(
        x.seen_from(&second, &m, &x.ch).await,
        (none.clone(), "not_invoked")
    );
    let far: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('aw-far', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(
        x.seen_from(&x.bot, &m, &far).await,
        (none.clone(), "other_channel")
    );

    // 이 오퍼레이터의 임대 — 살아 있으면 그것만 본다.
    let l = x.lease(&m).await;
    assert_eq!(see(&m).await, (all.clone(), "lease"));
    x.run(
        "update secret_turn_lease set auth_work_id = null, shadow_principal_id = null where id = $1::uuid",
        &[&l],
    )
    .await;
    assert_eq!(see(&m).await, (none.clone(), "lease"));
    // 끝나지 않고 만료됐다 — 박동이 끊긴 것만, 다시 주기 한도 안에서만.
    x.run(
        "update secret_turn_lease set expires_at = now() - interval '1 minute' where id = $1::uuid",
        &[&l],
    )
    .await;
    assert_eq!(see(&m).await, (none.clone(), "used"));
    x.run(expire, &[&m]).await;
    assert_eq!(see(&m).await, (all.clone(), "foreseen"));
    x.run(
        "update secret_turn_lease set operator_id = $2::uuid where id = $1::uuid",
        &[&l, &other],
    )
    .await;
    assert_eq!(see(&m).await, (none.clone(), "other_operator"));
    x.run(
        "update secret_turn_lease set expires_at = now() + interval '5 minutes' where id = $1::uuid",
        &[&l],
    )
    .await;
    assert_eq!(see(&m).await, (none.clone(), "other_operator"));
    x.run(
        "update secret_turn_lease set operator_id = $2::uuid where id = $1::uuid",
        &[&l, &x.operator],
    )
    .await;
    for left in [true, true, false] {
        x.run(expire, &[&m]).await;
        let want = if left {
            (all.clone(), "foreseen")
        } else {
            (none.clone(), "used")
        };
        assert_eq!(see(&m).await, want);
        if left {
            x.lease(&m).await;
        }
    }

    // 끝났다 — 그 뒤에 선 깨움이 있을 때만.
    let m = x.both().await;
    let l = x.lease(&m).await;
    x.end(&l).await;
    assert_eq!(see(&m).await, (none.clone(), "used"));
    x.run(
        "update wake set created_at = now() + interval '5 milliseconds' where message_id = $1::uuid",
        &[&m],
    )
    .await;
    assert_eq!(see(&m).await, (all.clone(), "foreseen"));
    x.lease(&m).await;

    // 부름이 닫혔거나 오래됐다.
    for sql in [
        "update wake set state = 'done', closed_at = now() where message_id = $1::uuid",
        "update wake set created_at = now() - interval '7 hours' where message_id = $1::uuid",
    ] {
        let m = x.both().await;
        x.run(sql, &[&m]).await;
        assert_eq!(see(&m).await, (none.clone(), "not_invoked"));
    }

    // 멈춘 일과 출처를 모르는 깨움 — 임대 뒤와 같다.
    let m = x.both().await;
    x.run(
        "update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' \
          where id = (select auth_work_id from wake where message_id = $1::uuid)",
        &[&m, &x.a.0.id],
    )
    .await;
    assert_eq!(see(&m).await, (grant.clone(), "foreseen"));
    x.lease(&m).await;
    let m = x.both().await;
    x.run(
        "update wake set auth_work_id = null, origin = 'unrecorded' where message_id = $1::uuid",
        &[&m],
    )
    .await;
    assert_eq!(see(&m).await, (grant, "foreseen"));
    x.lease(&m).await;
}

/// 임대 전에 읽어도 아무 줄도 생기거나 바뀌지 않는다 — 측정 줄만 뺀다.
#[tokio::test]
async fn reading_before_the_lease_writes_nothing() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    x.channel_grant(&x.bot).await;
    let m = x.both().await;
    let post = x.automation_run().await;
    let rows = async || -> String {
        sqlx::query_scalar(
            "select concat_ws(' ', \
               (select md5(string_agg(t::text, ',' order by t.id)) from secret_turn_lease t), \
               (select md5(string_agg(t::text, ',' order by t.id)) from mandate t), \
               (select md5(string_agg(t::text, ',' order by t.id)) from mandate_line t), \
               (select md5(string_agg(t::text, ',' order by t.id)) from auth_work t), \
               (select md5(string_agg(t::text, ',' order by t.id)) from wake t), \
               (select count(*)::text from audit_log))",
        )
        .fetch_one(&x.pool)
        .await
        .unwrap()
    };
    let before = rows().await;
    assert_eq!(x.seen_from(&x.bot, &m, &x.ch).await.1, "foreseen");
    assert_eq!(x.seen_from(&x.bot, &post, &x.ch).await.1, "foreseen");
    assert_eq!(rows().await, before);
    x.lease(&m).await;
    x.lease(&post).await;
    assert_ne!(rows().await, before);
}

/// 켤 때 확인하는 권한만 가진 역할로, 임대 전에 읽는 판정이 끝까지 돈다.
#[tokio::test]
async fn the_checked_privileges_are_enough_before_the_lease() {
    use harkroom_server::core::tool_work_judge as judge;
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    let role = format!("judge_ahead_{}", std::process::id());
    let run = async |q: String| {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&x.pool)
            .await
            .unwrap();
    };
    run(format!("create role {role} login password 'x'")).await;
    for (what, _) in judge::privileges() {
        run(match what.split_once('.') {
            Some((t, c)) => format!("grant select ({c}) on {t} to {role}"),
            None => format!("grant select on {what} to {role}"),
        })
        .await;
    }
    let opts = x.pool.connect_options().as_ref().clone();
    let narrow = PgPool::connect_with(opts.username(&role).password("x"))
        .await
        .unwrap();
    judge::enable(narrow.clone());
    x.channel_grant(&x.bot).await;
    let m = x.both().await;
    let fresh = x.seen_from(&x.bot, &m, &x.ch).await;
    let l = x.lease(&m).await;
    x.end(&l).await;
    x.run(
        "update wake set created_at = now() + interval '5 milliseconds' where message_id = $1::uuid",
        &[&m],
    )
    .await;
    let again = x.seen_from(&x.bot, &m, &x.ch).await;
    narrow.close().await;
    run(format!("drop owned by {role}")).await;
    run(format!("drop role {role}")).await;
    let want = (vec![LINE.to_owned(), RULE.to_owned()], "foreseen");
    assert_eq!((fresh, again), (want.clone(), want));
}

impl World {
    fn edit_state(&self) -> harkroom_server::core::msg_edit::EditState {
        harkroom_server::core::msg_edit::EditState {
            read: self.pool.clone(),
            write: self.pool.clone(),
        }
    }

    /// 앱이 하는 대로 `PATCH` 로 고친다 — 상태 코드.
    async fn edit(&self, who: &(Account, String), msg: &str, body: &str) -> u16 {
        let r = harkroom_server::core::msg_edit::routes(
            self.edit_state(),
            harkroom_server::auth::AuthPools {
                read: self.pool.clone(),
                write: Some(self.pool.clone()),
            },
            std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        let base = format!("http://{}", common::serve(r.router).await);
        let (s, _, _) = common::send(
            &base,
            axum::http::Method::PATCH,
            &format!("/channels/{}/messages/{msg}", self.ch),
            &[
                ("authorization", who.1.as_str()),
                ("content-type", "application/json"),
            ],
            &json!({ "body": body }).to_string(),
        )
        .await;
        s.as_u16()
    }

    /// 같은 사람이 세션이 아닌 인증으로 고친다 — 인증 층이 넣을 값을 요청에 바로 싣는다.
    async fn edit_by_token(&self, who: &Account, msg: &str, body: &str) -> u16 {
        use axum::extract::{Path, State};
        let mut req = axum::http::Request::builder()
            .method("PATCH")
            .header("content-type", "application/json")
            .body(axum::body::Body::from(json!({ "body": body }).to_string()))
            .unwrap();
        req.extensions_mut().insert(harkroom_server::auth::Auth {
            account: Some(who.clone()),
            operator: None,
            credential_hash: None,
            via: Some(harkroom_server::auth::Via::Pat),
        });
        harkroom_server::core::msg_edit::patch(
            State(std::sync::Arc::new(self.edit_state())),
            Path((self.ch.clone(), msg.to_owned())),
            req,
        )
        .await
        .status()
        .as_u16()
    }

    async fn wakes(&self, msg: &str) -> i64 {
        sqlx::query_scalar("select count(*) from wake where message_id = $1::uuid")
            .bind(msg)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// 글쓴이가 글을 고쳐 새로 부른 에이전트마다 고친 때의 새 뿌리 일이 선다. 이미 부른 에이전트의 일은 그대로다.
#[tokio::test]
async fn an_edit_gives_each_newly_called_agent_its_own_root() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    x.grant(&x.bot).await;
    let (head, first, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let m = x.say(&x.a, Some(&head), "please go").await;
    assert_eq!(x.wakes(&m).await, 0);
    assert_eq!(x.edit(&x.a, &m, "@aw-bot please go").await, 200);
    let w = x.work(&m, &x.bot.id).await.expect("root of the edit");
    assert_eq!((&w.1, &w.2, w.3), (&x.a.0.id, &m, true));
    assert_ne!(w.0, first);
    let same: bool = sqlx::query_scalar(
        "select k.created_at = m.edited_at and k.thread_root_id = m.thread_root_id \
           from auth_work k join message m on m.id = k.source_message_id where k.id = $1::uuid",
    )
    .bind(&w.0)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert!(same);
    // 그 글로 도는 턴의 판정과, 그 턴이 넘기는 일도 이 뿌리를 따른다.
    let l = x.lease(&m).await;
    assert_eq!(x.turn(&m).await, Some(w.0.clone()));
    let (closed, seen) = x.judged(&x.bot, &l).await;
    assert_eq!((closed, seen.root), (None, Some(w.0.clone())));
    let given = x
        .call(&x.bot, Some(&m), &x.ch, &head, "aw-second", "report")
        .await;
    let child = x.stamped(&given, &second, "team_delegated").await.unwrap();
    let up: String =
        sqlx::query_scalar("select parent_id::text from auth_work where id = $1::uuid")
            .bind(&child)
            .fetch_one(&x.pool)
            .await
            .unwrap();
    assert_eq!(up, w.0);
    x.end(&l).await;

    // 한 번 더 고쳐 다른 에이전트를 더한다.
    assert_eq!(x.edit(&x.a, &m, "@aw-bot @aw-second please go").await, 200);
    assert_eq!(x.work(&m, &x.bot.id).await.unwrap().0, w.0);
    let w2 = x.work(&m, &second.id).await.expect("root for the second");
    assert_eq!((&w2.1, &w2.2, w2.3), (&x.a.0.id, &m, true));
    assert_ne!(w2.0, w.0);

    // 한 번에 둘을 부르면 저마다 하나씩.
    let m = x.say(&x.a, Some(&head), "both").await;
    assert_eq!(x.edit(&x.a, &m, "@aw-bot @aw-second both").await, 200);
    let (a, b) = (
        x.work(&m, &x.bot.id).await.unwrap(),
        x.work(&m, &second.id).await.unwrap(),
    );
    assert_ne!(a.0, b.0);

    // 부르지 않는 고침은 아무 일도 세우지 않고, 남의 글은 고치지 못한다.
    let m = x.say(&x.a, Some(&head), "a note").await;
    assert_eq!(x.edit(&x.a, &m, "a longer note").await, 200);
    assert_eq!(x.edit(&x.b, &m, "@aw-bot mine").await, 403);
    assert_eq!(x.wakes(&m).await, 0);
}

/// 세션이 아닌 인증으로 고친 글은 부르기만 하고 일은 비운다. 나중에 세션으로 고쳐도 그때 새로 부른 에이전트만 얻는다.
#[tokio::test]
async fn only_a_session_edit_opens_roots_and_only_for_the_new_ones() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let m = x.say(&x.a, None, "please go").await;
    assert_eq!(x.edit_by_token(&x.a.0, &m, "@aw-bot please go").await, 200);
    assert_eq!(x.wakes(&m).await, 1);
    assert_eq!(x.work(&m, &x.bot.id).await, None);
    assert_eq!(x.edit(&x.a, &m, "@aw-bot @aw-second go").await, 200);
    assert_eq!(x.wakes(&m).await, 2);
    assert_eq!(x.work(&m, &x.bot.id).await, None);
    assert_eq!(x.work(&m, &second.id).await.unwrap().1, x.a.0.id);
}

/// 자동화·그림 누름 글을 고친 것과 고칠 수 있는 때가 지난 글은 일을 세우지 않는다.
#[tokio::test]
async fn an_edit_of_a_served_or_old_post_opens_nothing() {
    let Some(x) = world().await else { return };
    let roots = "select count(*) from auth_work";
    for key in ["automation", "uiAction", "uiCheck"] {
        let m = x.say(&x.a, None, "round").await;
        x.run(
            "update message set meta = coalesce(meta, '{}'::jsonb) || jsonb_build_object($2::text, '{}'::jsonb) where id = $1::uuid",
            &[&m, key],
        )
        .await;
        assert_eq!(x.edit(&x.a, &m, "@aw-bot round").await, 200, "{key}");
        assert_eq!(x.wakes(&m).await, 1, "{key}");
        assert_eq!(x.work(&m, &x.bot.id).await, None, "{key}");
    }
    let m = x.say(&x.a, None, "old").await;
    x.run(
        "update message set created_at = now() - interval '25 hours' where id = $1::uuid",
        &[&m],
    )
    .await;
    assert_eq!(x.edit(&x.a, &m, "@aw-bot old").await, 200);
    assert_eq!(x.wakes(&m).await, 0);
    assert_eq!(x.count(roots).await, 0);
}

/// 취소된 깨움이 있던 에이전트를 고친 글로 다시 부르면 그 에이전트만 비고, 함께 부른 에이전트는 제 뿌리를 얻는다.
#[tokio::test]
async fn calling_again_after_a_canceled_wake_leaves_the_others_rooted() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let m = x.say(&x.a, None, "@aw-bot go").await;
    let first = x.work(&m, &x.bot.id).await.unwrap().0;
    x.run(
        "update wake set state = 'canceled', closed_at = now() where message_id = $1::uuid",
        &[&m],
    )
    .await;
    assert_eq!(x.edit(&x.a, &m, "@aw-bot @aw-second go").await, 200);
    assert_eq!(x.wakes(&m).await, 3);
    assert_eq!(x.work(&m, &x.bot.id).await, None);
    let w = x.work(&m, &second.id).await.expect("root for the second");
    assert_ne!(w.0, first);
}

/// 위임장이 끝난 뒤 옛 글을 고쳐 불러도 끝난 위임장의 허락은 쓰지 못한다. 그 앞에 선 일도 그대로 닫혀 있다.
#[tokio::test]
async fn an_edit_after_the_mandate_ended_gets_no_old_permission() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, l) = x.started(&x.a, None).await;
    let early = x.say(&x.a, Some(&head), "one").await;
    let late = x.say(&x.a, Some(&head), "two").await;
    x.run(
        "insert into mandate_line (mandate_id, cap, scope, limits, granted_by, via) \
         select m.id, 'merge', 'repo:o/r', '{}', $2::uuid, 'button' from mandate m where m.root_message_id = $1::uuid",
        &[&head, &x.a.0.id],
    )
    .await;
    assert_eq!(x.edit(&x.a, &early, "@aw-second one").await, 200);
    let l2 = x.lease_of(&second, &early).await;
    assert_eq!(x.judged(&second, &l2).await.0, None);
    x.run(
        "update mandate set ended_at = now(), end_reason = 'owner' where root_message_id = $1::uuid",
        &[&head],
    )
    .await;
    assert_eq!(x.judged(&second, &l2).await.0, Some("ended_before"));
    x.end(&l2).await;
    assert_eq!(x.edit(&x.a, &late, "@aw-second two").await, 200);
    assert!(x.work(&late, &second.id).await.is_some());
    let l3 = x.lease_of(&second, &late).await;
    assert_eq!(x.judged(&second, &l3).await.0, Some("no_line"));
    assert_eq!(x.judged(&x.bot, &l).await.0, Some("ended_before"));
}

/// 글쓴이가 첫 글이나 답글을 고쳐 자기 에이전트를 새로 부르면 그 스레드의 위임장이 선다. 본문만 고치거나 남의 에이전트만 더하면 세우지도
/// 활동 시각을 밀지도 않고, 자기 에이전트를 더하면 같은 위임장을 잇는다.
#[tokio::test]
async fn an_edit_that_calls_the_owners_agent_starts_or_continues_one() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    agent(&x.pool, "aw-theirs", &x.b.0).await;
    let (first, _, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    x.open_line(&first, "{}", "button").await;
    let far = x.live(&first).await[0].0.clone();
    let far_at = x.active_at(&far).await;
    for reply in [false, true] {
        let head = x.say(&x.a, None, "note").await;
        let m = if reply {
            x.say(&x.a, Some(&head), "more").await
        } else {
            head.clone()
        };
        // 머리에 다른 스레드의 위임장이 적혀 있어도 그것을 잇지 않는다.
        x.set_key(&head, Some(&far)).await;
        assert_eq!(x.edit(&x.a, &m, "longer").await, 200);
        assert_eq!(x.edit(&x.a, &m, "@aw-theirs longer").await, 200);
        assert_eq!(x.wakes(&m).await, 1, "{reply}");
        assert!(x.live(&head).await.is_empty(), "{reply}");
        assert_eq!(x.key(&head).await, Some(far.clone()), "{reply}");

        assert_eq!(x.edit(&x.a, &m, "@aw-theirs @aw-bot go").await, 200);
        let live = x.live(&head).await;
        assert_eq!(live.len(), 1, "{reply}");
        assert_eq!(live[0].1, x.a.0.id, "{reply}");
        let new = live[0].0.clone();
        for id in [&head, &m] {
            assert_eq!(x.key(id).await, Some(new.clone()), "{reply}");
        }
        assert_eq!(x.active_at(&far).await, far_at, "{reply}");
        let vias: Vec<String> = sqlx::query_scalar(
            "select detail->>'via' from audit_log where action = 'mandate.created' and target = $1",
        )
        .bind(&new)
        .fetch_all(&x.pool)
        .await
        .unwrap();
        assert_eq!(vias, ["owner_edit"], "{reply}");
        // 다른 스레드의 줄은 못 쓰고, 이 스레드의 줄은 쓴다.
        let l = x.lease(&m).await;
        assert_eq!(x.judged(&x.bot, &l).await.0, Some("no_line"), "{reply}");
        x.open_line(&head, "{}", "button").await;
        assert_eq!(x.judged(&x.bot, &l).await.0, None, "{reply}");
        x.end(&l).await;

        let at = x.active_at(&new).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        assert_eq!(x.edit(&x.a, &m, "@aw-theirs @aw-bot go on").await, 200);
        agent(&x.pool, &format!("aw-other-{reply}"), &x.b.0).await;
        let more = format!("@aw-theirs @aw-bot @aw-other-{reply} go on");
        assert_eq!(x.edit(&x.a, &m, &more).await, 200);
        assert_eq!(x.wakes(&m).await, 3, "{reply}");
        assert_eq!(x.active_at(&new).await, at, "{reply}");
        assert_eq!(x.edit(&x.a, &m, &format!("{more} @aw-second")).await, 200);
        assert_ne!(x.active_at(&new).await, at, "{reply}");
        assert_eq!(x.live(&head).await, live, "{reply}");
        assert!(x.work(&m, &second.id).await.is_some(), "{reply}");
    }
}

/// 위임장이 끝난 스레드의 첫 글이나 답글을 고쳐 부르면 새로 시킨 일만 새 위임장을 쓴다. 옛 줄과 끝나기 전의 일은 닫힌 채다.
#[tokio::test]
async fn an_edit_after_the_end_carries_only_the_new_work() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for (why, reply) in [
        ("idle", false),
        ("idle", true),
        ("owner", false),
        ("owner", true),
    ] {
        let (head, _, first) = x.started(&x.a, None).await;
        let m = if reply {
            x.say(&x.a, Some(&head), "more").await
        } else {
            head.clone()
        };
        x.open_line(&head, "{}", "button").await;
        assert_eq!(x.judged(&x.bot, &first).await.0, None, "{why} {reply}");
        let old = x.live(&head).await[0].0.clone();
        x.end_mandate(&head, why).await;
        // 부르지 않는 고침은 끝난 스레드를 다시 열지 않는다.
        let kept = if reply { "more," } else { "@aw-bot go," };
        assert_eq!(x.edit(&x.a, &m, kept).await, 200);
        assert!(x.live(&head).await.is_empty(), "{why} {reply}");

        assert_eq!(x.edit(&x.a, &m, &format!("{kept} @aw-second")).await, 200);
        let new = x.live(&head).await[0].0.clone();
        assert_ne!(new, old, "{why} {reply}");
        for id in [&head, &m] {
            assert_eq!(x.key(id).await, Some(new.clone()), "{why} {reply}");
        }
        let l = x.lease_of(&second, &m).await;
        assert_eq!(x.judged(&second, &l).await.0, Some("no_line"));
        x.open_line(&head, "{}", "button").await;
        assert_eq!(x.judged(&second, &l).await.0, None, "{why} {reply}");
        x.end(&l).await;
        let closed = x.judged(&x.bot, &first).await.0;
        assert_eq!(closed, Some("ended_before"), "{why} {reply}");
        x.end(&first).await;
    }
}

/// 세우면 안 되는 고침 — 세션이 아닌 인증, 다른 사람, 남이 연 스레드, 자동화·그림 누름 글, 자동화·지워진 머리, 때가 지난 글, 이 글로 이미
/// 뿌리를 가진 에이전트.
#[tokio::test]
async fn only_the_owners_own_edit_starts_one() {
    let Some(x) = world().await else { return };
    x.run("update agent_config set user_decide = false", &[])
        .await;
    agent(&x.pool, "aw-theirs", &x.b.0).await;
    let all = "select count(*) from mandate";
    let own = x.say(&x.a, None, "note").await;

    for reply in [false, true] {
        let m = if reply {
            x.say(&x.a, Some(&own), "please").await
        } else {
            x.say(&x.a, None, "please").await
        };
        assert_eq!(x.edit_by_token(&x.a.0, &m, "@aw-bot please").await, 200);
        assert_eq!(x.wakes(&m).await, 1);
        assert_eq!(x.count(all).await, 0, "token {reply}");
        // 앞서 깬 자기 에이전트는 세지 않는다 — 이번 고침이 새로 깨운 것은 남의 에이전트뿐이다.
        let more = "@aw-bot @aw-theirs please";
        assert_eq!(x.edit(&x.a, &m, more).await, 200);
        assert_eq!(x.wakes(&m).await, 2);
        assert_eq!(x.count(all).await, 0, "only another's {reply}");
    }
    let m = x.say(&x.b, Some(&own), "please").await;
    assert_eq!(x.edit(&x.b, &m, "@aw-bot please").await, 200);
    assert_eq!(x.wakes(&m).await, 1);
    assert_eq!(x.count(all).await, 0, "someone else");
    let theirs = x.say(&x.b, None, "theirs").await;
    let m = x.say(&x.a, Some(&theirs), "please").await;
    assert_eq!(x.edit(&x.a, &m, "@aw-bot please").await, 200);
    assert_eq!(x.wakes(&m).await, 1);
    assert_eq!(x.count(all).await, 0, "another's thread");

    for key in ["automation", "uiAction", "uiCheck"] {
        let m = x.say(&x.a, Some(&own), "round").await;
        x.run(
            "update message set meta = jsonb_build_object($2::text, '{}'::jsonb) where id = $1::uuid",
            &[&m, key],
        )
        .await;
        assert_eq!(x.edit(&x.a, &m, "@aw-bot round").await, 200, "{key}");
        assert_eq!(x.wakes(&m).await, 1, "{key}");
        assert_eq!(x.count(all).await, 0, "{key}");
    }
    for spoil in [
        "update message set meta = '{\"automation\": {}}' where id = $1::uuid",
        "update message set deleted_at = now() where id = $1::uuid",
    ] {
        let h = x.say(&x.a, None, "note").await;
        let m = x.say(&x.a, Some(&h), "please").await;
        x.run(spoil, &[&h]).await;
        assert_eq!(x.edit(&x.a, &m, "@aw-bot please").await, 200, "{spoil}");
        assert_eq!(x.wakes(&m).await, 1, "{spoil}");
        assert_eq!(x.count(all).await, 0, "{spoil}");
    }
    for reply in [false, true] {
        let m = x.say(&x.a, reply.then_some(own.as_str()), "old").await;
        x.run(
            "update message set created_at = now() - interval '25 hours' where id = $1::uuid",
            &[&m],
        )
        .await;
        assert_eq!(x.edit(&x.a, &m, "@aw-bot old").await, 200);
        assert_eq!(x.wakes(&m).await, 0);
        assert_eq!(x.count(all).await, 0, "old {reply}");
    }

    let m = x.say(&x.a, None, "@aw-bot go").await;
    assert!(x.work(&m, &x.bot.id).await.is_some());
    x.run("delete from mandate", &[]).await;
    x.run(
        "update wake set state = 'canceled', closed_at = now() where message_id = $1::uuid",
        &[&m],
    )
    .await;
    assert_eq!(x.edit(&x.a, &m, "@aw-bot go again").await, 200);
    assert_eq!(x.wakes(&m).await, 2);
    assert_eq!(x.count(all).await, 0, "rooted before");
}

/// 고친 글로 불러도 다른 사람의 살아 있는 위임장은 그대로 둔다 — 이 스레드의 것이면 세우지 않고, 글에 적힌 것이면 키만 둔다.
#[tokio::test]
async fn an_edit_leaves_anothers_live_mandate_alone() {
    let Some(x) = world().await else { return };
    let theirs = async |head: &str| -> String {
        sqlx::query_scalar(
            "insert into mandate (owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
             values ($1::uuid, $1::uuid, $2::uuid, $3::uuid, $2::uuid) returning id::text",
        )
        .bind(&x.b.0.id)
        .bind(head)
        .bind(&x.ch)
        .fetch_one(&x.pool)
        .await
        .unwrap()
    };
    let far = x.say(&x.b, None, "theirs").await;
    let other = theirs(&far).await;
    for reply in [false, true] {
        let head = x.say(&x.a, None, "note").await;
        let m = if reply {
            x.say(&x.a, Some(&head), "more").await
        } else {
            head.clone()
        };
        let here = theirs(&head).await;
        let at = x.active_at(&here).await;
        assert_eq!(x.edit(&x.a, &m, "@aw-bot go").await, 200);
        assert_eq!(x.wakes(&m).await, 1);
        assert_eq!(x.live(&head).await, [(here.clone(), x.b.0.id.clone())]);
        assert_eq!((x.key(&head).await, x.key(&m).await), (None, None));
        assert_eq!(x.active_at(&here).await, at);

        let head = x.say(&x.a, None, "note").await;
        let m = if reply {
            x.say(&x.a, Some(&head), "more").await
        } else {
            head.clone()
        };
        for id in [&head, &m] {
            x.set_key(id, Some(&other)).await;
        }
        assert_eq!(x.edit(&x.a, &m, "@aw-bot go").await, 200);
        let live = x.live(&head).await;
        assert_eq!((live.len(), &live[0].1), (1, &x.a.0.id), "{reply}");
        for id in [&head, &m] {
            assert_eq!(x.key(id).await, Some(other.clone()), "{reply}");
        }
    }
}

/// 한 스레드의 첫 글과 답글을 고치는 것, 새 답글, 카드 승인이 한꺼번에 와도 모두 되고 위임장은 하나다.
#[tokio::test]
async fn edits_replies_and_approvals_at_once_share_one_mandate() {
    let Some(x) = world().await else { return };
    x.switch_on().await;
    let second = x.agent_named("aw-second").await;
    for round in 0..8u64 {
        let (head, _, l) = x.started(&x.a, None).await;
        let one = x.say(&x.a, Some(&head), "one").await;
        let two = x.say(&x.a, Some(&head), "two").await;
        let (_, req) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
        x.end(&l).await;
        // 짝수 회차는 위임장이 없는 스레드, 홀수 회차는 있는 스레드.
        if round % 2 == 0 {
            x.run(
                "delete from mandate where root_message_id = $1::uuid",
                &[&head],
            )
            .await;
        }
        let press = async {
            tokio::time::sleep(std::time::Duration::from_millis(round * 2)).await;
            x.press(&x.bot, &req, &x.a.0.id, "approve_work").await
        };
        let (a, b, c, said, pressed) = tokio::join!(
            x.edit(&x.a, &head, "@aw-bot @aw-second go"),
            x.edit(&x.a, &one, "@aw-second one"),
            x.edit(&x.a, &two, "@aw-bot two"),
            x.say(&x.a, Some(&head), "@aw-bot go"),
            press,
        );
        assert_eq!((a, b, c), (200, 200, 200), "{round}");
        assert_eq!(pressed, "granted", "{round}");
        let live = x.live(&head).await;
        assert_eq!(live.len(), 1, "{round}");
        for id in [&head, &one, &two, &said] {
            assert_eq!(x.key(id).await, Some(live[0].0.clone()), "{round}");
        }
        assert!(x.work(&head, &second.id).await.is_some(), "{round}");
    }
}

/// 일이 비었거나 담당이 다른 임대의 까닭 기록(`core::lease_work_gap`) 도우미.
impl World {
    /// 임대 `lease` 의 (`gap`, `branch`, `side`, `from`). 남길 것이 없으면 `None`.
    async fn gap(
        &self,
        who: &Account,
        lease: &str,
    ) -> Option<(String, String, String, Option<String>)> {
        let e = lease_work_gap::look(&self.pool, &who.id, &self.ch, &self.ch, lease)
            .await
            .unwrap()?;
        assert_eq!(e.kind, "auth_work.lease_gap");
        assert_eq!(e.account_id.as_deref(), Some(who.id.as_str()));
        assert_eq!(e.ref_id.as_deref(), Some(lease));
        let d = e.detail.unwrap();
        let s = |k: &str| d[k].as_str().map(str::to_owned);
        assert_eq!(
            s("work").is_some(),
            s("gap").as_deref() == Some("other_assignee")
        );
        Some((s("gap")?, s("branch")?, s("side")?, s("from")))
    }

    async fn why(&self, who: &Account, lease: &str) -> String {
        self.gap(who, lease).await.expect("no gap").1
    }

    /// 임대 `lease` 를 낸 깨움을 그 출처의 빈 깨움으로 바꾸고 임대의 일도 비운다.
    async fn blanked(&self, lease: &str, origin: &'static str) {
        self.run(
            "update wake w set origin = $2, auth_work_id = null from secret_turn_lease l \
              where l.id = $1::uuid and w.account_id = l.agent_id and w.message_id = l.cause_message_id",
            &[lease, origin],
        )
        .await;
        self.run(
            "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
            &[lease],
        )
        .await;
    }
}

/// 제 일을 가진 턴은 남기지 않고, 글로 불린 턴은 부른 쪽과의 사이로 가른다. 거기서 이어진 빈 턴은 앞 임대를 가리킨다.
#[tokio::test]
async fn a_lease_gap_names_the_turn_it_came_from() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, l) = x.started(&x.a, None).await;
    assert_eq!(x.gap(&x.bot, &l).await, None);

    let called = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "none")
        .await;
    x.end(&l).await;
    let l2 = x.lease_of(&second, &called).await;
    let of = |g: &str, b: &str, s: &str, f: &str| {
        Some((g.to_owned(), b.to_owned(), s.to_owned(), Some(f.to_owned())))
    };
    assert_eq!(
        x.gap(&second, &l2).await,
        of("other_assignee", "called_only", "meant", &l)
    );
    // 담당이 아닌 턴의 부름과, 그 빈 턴의 위임.
    let back = x
        .call(&second, Some(&called), &x.ch, &head, "aw-bot", "none")
        .await;
    x.end(&l2).await;
    let l3 = x.lease(&back).await;
    assert_eq!(
        x.gap(&x.bot, &l3).await,
        of("blank", "from_called", "cut", &l2)
    );
    let given = x
        .call(&x.bot, Some(&back), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l3).await;
    let l4 = x.lease_of(&second, &given).await;
    let passed = of("blank", "from_blank", "passed", &l3);
    assert_eq!(x.gap(&second, &l4).await, passed);
    // 그 위임의 결말도 보고 글을 쓴 턴이 아니라 위임을 건 턴을 가리킨다.
    x.report(&second, &given, &x.ch, &head).await;
    x.end(&l4).await;
    let done = x.woken_by(&x.bot, "delegation_done").await;
    let l5 = x.lease(&done).await;
    assert_eq!(x.gap(&x.bot, &l5).await, passed);
}

/// 일을 주고받는 사이의 부름이 제 일로 이어지지 않았으면 방향을 남긴다.
#[tokio::test]
async fn a_lease_gap_tells_which_side_was_called() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l, m, child) = x.handed().await;
    let down = x
        .call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "none")
        .await;
    x.end(&l).await;
    let l2 = x.lease_of(&second, &down).await;
    assert_eq!(x.gap(&second, &l2).await, None);
    let put = "update secret_turn_lease set auth_work_id = $2::uuid where id = $1::uuid";
    x.run(put, &[&l2, &root]).await;
    assert_eq!(x.why(&second, &l2).await, "called_below");
    let up = x
        .call(&second, Some(&m), &x.ch, &head, "aw-bot", "none")
        .await;
    let l3 = x.lease(&up).await;
    x.run(put, &[&l3, &child]).await;
    assert_eq!(x.why(&x.bot, &l3).await, "called_above");
}

/// 일부러 잇지 않는 것·잇지 않는 길·가를 수 없는 것을 서로 다른 코드로 남긴다.
#[tokio::test]
async fn lease_gaps_are_told_apart_by_reason() {
    let Some(x) = world().await else { return };
    let (head, root, l) = x.started(&x.a, None).await;
    let card = x.ask(&head, &head).await;
    x.end(&l).await;
    x.answer(&card, &x.b.0.id).await;
    let l = x.lease(&card).await;
    let g = x.gap(&x.bot, &l).await.unwrap();
    assert_eq!((g.1.as_str(), g.2.as_str()), ("card_other_person", "meant"));
    x.end(&l).await;

    let (msg, work, l) = x.started(&x.a, Some(&head)).await;
    for (origin, branch, side) in [
        ("automation", "automation", "meant"),
        ("ask_closed", "ask_closed", "path"),
        ("ask_step", "ask_step", "path"),
        ("ui_action", "ui_action", "path"),
        ("scheduled_post", "scheduled_post", "path"),
        ("plan_start", "plan_start", "path"),
        ("system_line", "system_line", "path"),
        ("message_edit", "person_unrooted", "unknown"),
        ("human_reply", "person_unrooted", "unknown"),
        ("scheduled", "no_turn", "unknown"),
        ("objective_loop", "objective_loop", "unknown"),
        ("pr_watch", "pr_watch", "unknown"),
        ("quota_wait", "quota_wait", "unknown"),
        ("delegation_done", "call_unknown", "unknown"),
        ("unrecorded", "unrecorded", "unknown"),
    ] {
        x.blanked(&l, origin).await;
        let g = x.gap(&x.bot, &l).await.unwrap();
        assert_eq!((g.1.as_str(), g.2.as_str()), (branch, side), "{origin}");
    }
    // 깨움에는 일이 있는데 임대만 비었다 → 깨움끼리 갈렸다 → 깨움이 없다.
    x.run(
        "update wake set auth_work_id = $2::uuid, origin = 'human_reply' where message_id = $1::uuid",
        &[&msg, &work],
    )
    .await;
    assert_eq!(x.why(&x.bot, &l).await, "unread");
    x.run(
        "insert into wake (account_id, message_id, reason, origin, auth_work_id) \
         select w.account_id, w.message_id, 'thread_reply', 'human_reply', $2::uuid from wake w where w.message_id = $1::uuid limit 1",
        &[&msg, &root],
    )
    .await;
    assert_eq!(x.why(&x.bot, &l).await, "mixed");
    x.run(
        "update wake set state = 'canceled' where message_id = $1::uuid",
        &[&msg],
    )
    .await;
    assert_eq!(x.why(&x.bot, &l).await, "no_wake");
}

/// 멈춘 위임의 결말은 일부러 비운 것이고, 닫힌 뒤의 소식과도 갈린다.
#[tokio::test]
async fn a_lease_gap_of_a_stopped_call_is_meant() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, l, m, _) = x.handed().await;
    x.end(&l).await;
    let l2 = x.lease_of(&second, &m).await;
    x.report(&second, &m, &x.ch, &head).await;
    x.end(&l2).await;
    let done = x.woken_by(&x.bot, "delegation_done").await;
    let l = x.lease(&done).await;
    assert_eq!(x.gap(&x.bot, &l).await, None);
    let d = x.delegation_of(&m).await;
    x.blanked(&l, "delegation_done").await;
    assert_eq!(x.why(&x.bot, &l).await, "unlinked");
    x.ended_by_post(&d, &second, "failed").await;
    x.blanked(&l, "delegation_update").await;
    assert_eq!(x.why(&x.bot, &l).await, "late_news");
    x.outcome(&d, "closed", Some("superseded")).await;
    assert_eq!(x.why(&x.bot, &l).await, "call_replaced");
    x.outcome(&d, "canceled", None).await;
    assert_eq!(x.why(&x.bot, &l).await, "call_stopped");
}

/// 임대를 내면 기록이 따라 서고, 기록의 읽기나 쓰기가 실패해도 임대와 거기 적힌 일·머지 판정은 같다.
#[tokio::test]
async fn a_lease_is_issued_whether_or_not_its_gap_is_recorded() {
    let Some(x) = world().await else { return };
    lease_work_gap::enable(x.pool.clone());
    harkroom_server::core::measure::enable(x.pool.clone());
    let second = x.agent_named("aw-second").await;
    let rows = || async {
        sqlx::query_scalar::<_, String>(
            "select ref_id from measure_event where kind = 'auth_work.lease_gap' order by created_at",
        )
        .fetch_all(&x.pool)
        .await
        .unwrap()
    };
    let (head, root, l) = x.started(&x.a, None).await;
    let mut calls = vec![];
    for _ in 0..3 {
        calls.push(
            x.call(&x.bot, Some(&head), &x.ch, &head, "aw-second", "none")
                .await,
        );
    }
    x.end(&l).await;
    let first = x.lease_of(&second, &calls[0]).await;
    for _ in 0..100 {
        if !rows().await.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(rows().await, std::slice::from_ref(&first));
    let want = x.judged(&second, &first).await.0;
    assert_eq!(want, Some("not_assignee"));

    for (i, breaks, mends) in [
        (
            1,
            "alter table team_delegation_item rename column outcome to outcome_gone",
            "alter table team_delegation_item rename column outcome_gone to outcome",
        ),
        (
            2,
            "alter table measure_event rename to measure_event_gone",
            "alter table measure_event_gone rename to measure_event",
        ),
    ] {
        x.run(breaks, &[]).await;
        let l = x.lease_of(&second, &calls[i]).await;
        if i == 1 {
            let e = lease_work_gap::look(&x.pool, &second.id, &x.ch, &head, &l).await;
            assert!(e.is_err(), "the read should fail");
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        x.run(mends, &[]).await;
        assert_eq!(x.turn_of(&second, &calls[i]).await, Some(root.clone()));
        assert_eq!(x.judged(&second, &l).await.0, want);
    }
    assert_eq!(rows().await, [first]);
}

/// 시킨 본인의 멈춤 뒤 서버가 건 예약·PR 감시 정리(`core/requester_wakes.rs`) 도우미.
impl World {
    /// 시킨 사람 계산과 감시 닫기를 켠다.
    fn asker_ready(&self) {
        harkroom_server::core::principal_shadow::enable();
        harkroom_server::core::principal_shadow::enable_watch();
        harkroom_server::core::requester_wakes::enable_watch();
    }

    /// `who` 가 봇의 자기 턴(원인 글 `cause`)을 멈췄다 — 일에 취소를 적고 정리한다.
    async fn stopped_by(&self, who: &Account, head: &str, cause: &str) {
        wake_origin::cancel_turn(
            &self.pool,
            &self.bot.id,
            &self.ch,
            head,
            cause,
            &who.id,
            StopVia::Requester,
        )
        .await;
        harkroom_server::core::turn_settle::settle_canceled_turn_of(
            &self.pool,
            head,
            &self.bot.id,
            "",
            &who.id,
        )
        .await;
    }

    /// 감시 `watch` 에 남은 몫의 일들(모름은 `-`). 구독이 없으면 `None`.
    async fn shares(&self, watch: &str) -> Option<Vec<String>> {
        sqlx::query_scalar(
            "select array(select coalesce(p.auth_work_id::text, '-') from pr_watch_work p where p.watch_id = s.watch_id order by 1) \
               from pr_watch_subscriber s where s.watch_id = $1::uuid",
        )
        .bind(watch)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }
}

/// A 와 B 가 함께 건 감시에서 B 가 멈추면 B 의 몫만 사라지고, 다음 소식은 A 의 일로 한 번만 깨운다. B 만 건 감시는 구독째 사라진다.
/// 시킨 사람이 빈 구독은 다른 몫이 실제로 있을 때만 B 의 몫을 지운다.
#[tokio::test]
async fn a_requesters_stop_drops_only_their_share_of_a_watch() {
    let Some(x) = world().await else { return };
    x.asker_ready();
    let (head, a1, l) = x.started(&x.a, None).await;
    let both = x.watch(&x.bot, 1, &head, Some(&l)).await;
    let owners = x.watch(&x.bot, 2, &head, Some(&l)).await;
    x.end(&l).await;
    let (by_b, b1, l) = x.started(&x.b, Some(&head)).await;
    assert_eq!(x.watch(&x.bot, 1, &head, Some(&l)).await, both);
    let alone = x.watch(&x.bot, 3, &head, Some(&l)).await;
    let blank = x.watch(&x.bot, 4, &head, Some(&l)).await;
    let older = x.watch(&x.bot, 5, &head, Some(&l)).await;
    let differs = x.watch(&x.bot, 6, &head, Some(&l)).await;
    for w in [&blank, &older] {
        x.run(
            "update pr_watch_subscriber set shadow_principal_id = null where watch_id = $1::uuid",
            &[w],
        )
        .await;
    }
    x.run(
        "insert into pr_watch_work (watch_id, account_id, thread_root_id, lane) \
         select watch_id, account_id, thread_root_id, '' from pr_watch_subscriber where watch_id = $1::uuid",
        &[&older],
    )
    .await;
    x.run(
        "update pr_watch_subscriber set shadow_principal_id = $2::uuid where watch_id = $1::uuid",
        &[&differs, &x.a.0.id],
    )
    .await;
    assert_eq!(x.shares(&both).await, Some(sorted(&[&a1, &b1])));

    x.stopped_by(&x.b.0, &head, &by_b).await;
    x.end(&l).await;
    assert_eq!(x.shares(&both).await, Some(vec![a1.clone()]));
    assert_eq!(x.shares(&owners).await, Some(vec![a1.clone()]));
    assert_eq!(x.shares(&alone).await, None);
    assert_eq!(x.shares(&blank).await, Some(vec![b1.clone()]));
    assert_eq!(x.shares(&older).await, Some(vec!["-".to_owned()]));
    assert_eq!(x.shares(&differs).await, Some(vec![b1.clone()]));

    x.merged(&x.bot, &both).await;
    assert_eq!(x.works_of(&x.bot, "pr_watch").await, [a1]);
}

/// 한도 대기는 B 의 것만 닫힌다. 줄에 시킨 사람이 비었으면 일이 맞아도 남는다. 스위치 시험의 결과 알림처럼 다른 표지의 줄도 남는다.
#[tokio::test]
async fn a_requesters_stop_closes_only_their_server_waits() {
    let Some(x) = world().await else { return };
    x.asker_ready();
    let (head, a1, l) = x.started(&x.a, None).await;
    x.end(&l).await;
    let (by_b, b1, _) = x.started(&x.b, Some(&head)).await;
    assert!(x.stalled(&x.bot, &head, &head).await);
    assert!(x.stalled(&x.bot, &head, &by_b).await);
    assert_eq!(x.reserved(&x.bot).await, sorted(&[&a1, &b1]));
    let line: String = sqlx::query_scalar(
        "select message_id::text from agent_wake where auth_work_id = $1::uuid and canceled_at is null",
    )
    .bind(&b1)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    let shadow =
        "update message set shadow_principal_id = nullif($2, '')::uuid where id = $1::uuid";
    let marked = "update message set meta = $2::jsonb where id = $1::uuid";
    for by in ["", x.a.0.id.as_str()] {
        x.run(shadow, &[&line, by]).await;
        x.stopped_by(&x.b.0, &head, &by_b).await;
        assert_eq!(x.reserved(&x.bot).await, sorted(&[&a1, &b1]), "{by}");
    }
    x.run(shadow, &[&line, &x.b.0.id]).await;
    let meta: String = sqlx::query_scalar("select meta::text from message where id = $1::uuid")
        .bind(&line)
        .fetch_one(&x.pool)
        .await
        .unwrap();
    x.run(marked, &[&line, r#"{"switchTrial":{},"wake":{}}"#])
        .await;
    x.stopped_by(&x.b.0, &head, &by_b).await;
    assert_eq!(x.reserved(&x.bot).await, sorted(&[&a1, &b1]));
    // 목적 다시 알림 줄에는 시킨 사람이 적히지 않는다 — 일만 본다.
    x.run(marked, &[&line, r#"{"wake":{"loop":{}}}"#]).await;
    x.run(shadow, &[&line, ""]).await;
    x.stopped_by(&x.b.0, &head, &by_b).await;
    assert_eq!(x.reserved(&x.bot).await, std::slice::from_ref(&a1));
    // 한도 대기 줄 그대로일 때도 닫히고, 줄에 닫힌 때가 적힌다.
    x.run(marked, &[&line, &meta]).await;
    x.run(shadow, &[&line, &x.b.0.id]).await;
    x.run(
        "update agent_wake set canceled_at = null where message_id = $1::uuid",
        &[&line],
    )
    .await;
    x.stopped_by(&x.b.0, &head, &by_b).await;
    assert_eq!(x.reserved(&x.bot).await, [a1]);
    let closed: bool = sqlx::query_scalar(
        "select meta->'wake'->>'canceledAt' is not null from message where id = $1::uuid",
    )
    .bind(&line)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert!(closed);
}

/// 소식이 이미 깨움으로 섰으면: 아직 턴이 안 뜬 B 의 깨움만 닫는다. 러너가 쥔 것과 A 의 것은 남는다.
#[tokio::test]
async fn a_requesters_stop_closes_their_fired_wakes_no_turn_holds() {
    let Some(x) = world().await else { return };
    x.asker_ready();
    let (head, a1, l) = x.started(&x.a, None).await;
    let first = x.watch(&x.bot, 1, &head, Some(&l)).await;
    let second = x.watch(&x.bot, 2, &head, Some(&l)).await;
    x.end(&l).await;
    let (by_b, b1, l) = x.started(&x.b, Some(&head)).await;
    x.watch(&x.bot, 1, &head, Some(&l)).await;
    x.watch(&x.bot, 2, &head, Some(&l)).await;
    x.merged(&x.bot, &first).await;
    x.run(
        "update wake set claimed_until = now() + interval '1 minute', claimed_by = 'op' where auth_work_id = $1::uuid and origin = 'pr_watch'",
        &[&b1],
    )
    .await;
    x.merged(&x.bot, &second).await;
    // 깨움은 inbox 줄 없이 선다(옮긴 뒤의 모양).
    x.run(
        "update wake set inbox_id = null where origin = 'pr_watch' and $1 = ''",
        &[""],
    )
    .await;
    assert_eq!(
        x.works_of(&x.bot, "pr_watch").await,
        sorted(&[&a1, &a1, &b1, &b1])
    );
    x.stopped_by(&x.b.0, &head, &by_b).await;
    assert_eq!(
        x.works_of(&x.bot, "pr_watch").await,
        sorted(&[&a1, &a1, &b1])
    );
}

/// 소식을 보내는 도중의 멈춤: 구독이나 몫을 읽은 뒤에 지워졌으면 깨우지 않고, 구독을 잡은 채 깨우는 중이면 멈춤이 기다렸다가 그 깨움을 닫는다.
#[tokio::test]
async fn a_stop_during_the_news_leaves_no_blank_wake() {
    let Some(x) = world().await else { return };
    x.asker_ready();
    let bot = x.bot.id.clone();
    let (head, a1, l) = x.started(&x.a, None).await;
    let both = x.watch(&x.bot, 1, &head, Some(&l)).await;
    x.end(&l).await;
    let (by_b, b1, l) = x.started(&x.b, Some(&head)).await;
    x.watch(&x.bot, 1, &head, Some(&l)).await;
    let alone = x.watch(&x.bot, 2, &head, Some(&l)).await;

    let mut c = x.pool.acquire().await.unwrap();
    let read = wake_origin::watch_stamps(&mut c, &both, &bot, &head).await;
    let lone = wake_origin::watch_stamps(&mut c, &alone, &bot, &head).await;
    drop(c);

    // 깨우는 쪽이 구독을 잡고 있다 — 멈춤은 기다렸다가, 그 사이 선 깨움까지 닫는다.
    let mut tx = x.pool.begin().await.unwrap();
    let s = wake_origin::watch_still(&mut tx, &alone, &bot, &head, &lone[0])
        .await
        .unwrap()
        .expect("아직 있다");
    assert_eq!(s.work(), Some(b1.as_str()));
    let line: String = sqlx::query_scalar(
        "insert into message(channel_id, thread_root_id, author_id, body, kind) \
         values ($1::uuid, $2::uuid, $3::uuid, 'x', 'system') returning id::text",
    )
    .bind(&x.ch)
    .bind(&head)
    .bind(&bot)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "insert into wake(account_id, message_id, reason, wire_id, origin, auth_work_id) \
         values ($1::uuid, $2::uuid, 'wake', nextval(pg_get_serial_sequence('inbox', 'id')), 'pr_watch', $3::uuid)",
    )
    .bind(&bot)
    .bind(&line)
    .bind(s.work())
    .execute(&mut *tx)
    .await
    .unwrap();
    let stop = x.stopped_by(&x.b.0, &head, &by_b);
    tokio::pin!(stop);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(500), &mut stop)
            .await
            .is_err(),
        "구독을 잡은 동안 기다린다"
    );
    tx.commit().await.unwrap();
    stop.await;
    assert!(x.works_of(&x.bot, "pr_watch").await.is_empty());

    // 멈춘 뒤에 깨우려 한다 — 미리 읽어 둔 도장이라도 B 의 것은 서지 않는다.
    let mut c = x.pool.acquire().await.unwrap();
    for (watch, stamps) in [(&both, &read), (&alone, &lone)] {
        for s in stamps {
            let still = wake_origin::watch_still(&mut c, watch, &bot, &head, s)
                .await
                .unwrap();
            let want = (s.work() == Some(a1.as_str())).then(|| s.clone());
            assert_eq!(still, want);
        }
    }
    // 구독이 사라졌으면 일이 빈 도장도 서지 않는다. 몫이 적힌 적 없는 옛 구독은 지금처럼 깬다.
    let blank = Stamp::unknown(wake_origin::WakeOrigin::PrWatch);
    for (watch, stands) in [(&alone, false), (&both, true)] {
        x.run(
            "delete from pr_watch_work where watch_id = $1::uuid",
            &[watch],
        )
        .await;
        let still = wake_origin::watch_still(&mut c, watch, &bot, &head, &blank)
            .await
            .unwrap();
        assert_eq!(still.is_some(), stands);
    }
}

/// 같은 갈래가 그 사이 다시 걸었으면 소식은 지금 적힌 일로 깬다.
#[tokio::test]
async fn news_follows_a_share_armed_again_meanwhile() {
    let Some(x) = world().await else { return };
    x.asker_ready();
    let bot = x.bot.id.clone();
    let (head, _, l) = x.started(&x.a, None).await;
    let w = x.watch(&x.bot, 1, &head, Some(&l)).await;
    x.end(&l).await;
    let mut c = x.pool.acquire().await.unwrap();
    let read = wake_origin::watch_stamps(&mut c, &w, &bot, &head).await;
    let (_, a2, l) = x.started(&x.a, Some(&head)).await;
    x.watch(&x.bot, 1, &head, Some(&l)).await;
    let still = wake_origin::watch_still(&mut c, &w, &bot, &head, &read[0])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(still.work(), Some(a2.as_str()));
}

/// B 가 멈춘 뒤에는 턴 끝 판정도 계획 훑기도 B 의 일을 실은 다시 알림을 세우지 않는다.
#[tokio::test]
async fn no_reminder_carries_the_work_its_requester_stopped() {
    let Some(x) = world().await else { return };
    x.asker_ready();
    let (head, b1, l) = x.started(&x.b, None).await;
    x.watch(&x.bot, 1, &head, Some(&l)).await;
    assert_eq!(x.sweep(&head).await, Some(b1.clone()));
    assert_eq!(
        x.remind(&head, Reminder::TurnEnd(&l), &head).await,
        Some(b1)
    );
    x.stopped_by(&x.b.0, &head, &head).await;
    x.end(&l).await;
    assert_eq!(x.sweep(&head).await, None);
    assert_eq!(x.remind(&head, Reminder::TurnEnd(&l), &head).await, None);
}

/// 큐 감시의 줄을 손으로 놓는 도우미.
impl World {
    /// 위임자 `aw-bot` 에게 이런 줄이 될 일 하나 — (감시에 적을 일, 위임자의 일). 앞 위임은 다시 열어 둔다.
    async fn line_of(&self, head: &str, kind: &str) -> (Option<String>, String) {
        let second = self.agent_named("aw-second").await;
        if kind == "blank" {
            return (None, String::new());
        }
        if kind == "other" {
            let m = self.say(&self.a, Some(head), "@aw-second go").await;
            return (self.work(&m, &second.id).await.map(|w| w.0), String::new());
        }
        let (cause, root, l) = self.started(&self.a, Some(head)).await;
        let m = self
            .call(
                &self.bot,
                Some(&cause),
                &self.ch,
                head,
                "aw-second",
                "report",
            )
            .await;
        self.end(&l).await;
        let child = self.stamped(&m, &second, "team_delegated").await.unwrap();
        self.reopened(head).await;
        match kind {
            "live" => {}
            "canceled" => self.mark_stopped(&root).await,
            "below" => self.mark_stopped(&child).await,
            k => panic!("{k}"),
        }
        (Some(child), root)
    }

    /// 새 위임이 갈음한 앞 위임까지 다시 연다.
    async fn reopened(&self, head: &str) {
        self.run(
            "update team_delegation_item i set outcome = null, closed_at = null, closed_reason = null, closed_by_message_id = null \
               from team_delegation d where d.id = i.delegation_id and d.thread_root_id = $1::uuid",
            &[head],
        )
        .await;
    }

    /// 감시에 적힌 줄을 이 일들로 바꾼다(차례대로).
    async fn lines(&self, watch: &str, who: &Account, head: &str, works: &[Option<String>]) {
        self.run(
            "delete from pr_watch_work where watch_id = $1::uuid",
            &[watch],
        )
        .await;
        for (n, w) in works.iter().enumerate() {
            sqlx::query(
                "insert into pr_watch_work(watch_id, account_id, thread_root_id, lane, auth_work_id, armed_at) \
                 values ($1::uuid, $2::uuid, $3::uuid, $4, $5::uuid, now() + $6 * interval '1 second')",
            )
            .bind(watch)
            .bind(&who.id)
            .bind(head)
            .bind(w.as_ref().map(|_| format!("line {n}")).unwrap_or_default())
            .bind(w)
            .bind(n as i32)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    /// 이 DB 에서 잠금을 기다리는 연결이 `n` 개가 될 때까지.
    ///
    /// 알림(NOTIFY)을 보내는 커밋이 서로 기다리는 잠금은 뺀다 — Postgres 하나에 하나뿐이라, 나란히 도는 다른 시험 DB 의 커밋도 기다린다.
    async fn blocked(&self, n: i64) {
        for _ in 0..400 {
            let now: i64 = sqlx::query_scalar(
                "select count(distinct l.pid) from pg_locks l join pg_stat_activity a on a.pid = l.pid \
                  where a.datname = current_database() and not l.granted \
                    and not (l.locktype = 'object' and l.database = 0 and l.classid = 'pg_database'::regclass and l.objid = 0)",
            )
            .fetch_one(&self.pool)
            .await
            .unwrap();
            if now >= n {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("{n} 개가 기다리지 않는다");
    }
}

/// 큐 감시가 끝나면 위임자는 살아 있는 자기 일의 줄에서, 없으면 모르는 줄에서 한 번 깬다. 자기 일이 취소됐고 다른 근거가 없으면 깨지 않는다.
/// 담당은 어느 경우든 줄마다 깬다.
#[tokio::test]
async fn a_lead_wakes_only_where_its_own_work_may_stand() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for (n, (kinds, at)) in [
        (&["live", "canceled"][..], &[0][..]),
        (&["canceled", "live", "blank"], &[1]),
        (&["live", "live"], &[0, 1]),
        // 취소된 줄이 먼저여도 모르는 줄에서 깬다.
        (&["canceled", "blank", "below"], &[1]),
        (&["other", "blank"], &[1]),
        (&["canceled", "other"], &[]),
        (&["other", "canceled"], &[]),
        (&["canceled"], &[]),
        (&["other", "other"], &[0]),
        // 담당의 일만 멈췄다.
        (&["below"], &[0]),
        (&["canceled", "below"], &[1]),
    ]
    .into_iter()
    .enumerate()
    {
        let (head, _, _, m, _) = x.handed().await;
        let l = x.lease_of(&second, &m).await;
        let w = x.watch(&second, 100 + n as i64, &head, Some(&l)).await;
        x.end(&l).await;
        let mut lines = Vec::new();
        for k in kinds {
            lines.push(x.line_of(&head, k).await);
        }
        let works: Vec<_> = lines.iter().map(|l| l.0.clone()).collect();
        x.lines(&w, &second, &head, &works).await;
        x.merged(&second, &w).await;
        // 소식 글마다 (담당의 일, 위임자가 깼나, 위임자의 일).
        let got: Vec<(Option<String>, bool, Option<String>)> = sqlx::query_as(
            "select d.auth_work_id::text, l.id is not null, l.auth_work_id::text from wake d \
               join message m on m.id = d.message_id and m.thread_root_id = $1::uuid \
               left join wake l on l.message_id = d.message_id and l.origin = 'pr_watch_lead' and l.account_id = $2::uuid \
              where d.origin = 'pr_watch' and d.account_id = $3::uuid order by m.seq",
        )
        .bind(&head)
        .bind(&x.bot.id)
        .bind(&second.id)
        .fetch_all(&x.pool)
        .await
        .unwrap();
        let want: Vec<_> = lines
            .iter()
            .enumerate()
            .map(|(i, (work, root))| {
                let woke = at.contains(&i);
                let own = (woke && kinds[i] == "live").then(|| root.clone());
                (work.clone(), woke, own)
            })
            .collect();
        assert_eq!(got, want, "{kinds:?}");
    }
}

/// 위쪽 에이전트의 멈춤과 큐 감시의 끝이 겹친다 — 아래 위임은 이미 보고됐다. 멈춤이 먼저면 위임자는 깨지 않고, 깨움이 먼저면 취소를 적는 문장이
/// 그 깨움의 커밋을 기다린다.
#[tokio::test]
async fn a_stop_far_above_and_a_lead_wake_never_miss_each_other() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    for (n, stop_first) in [true, false].into_iter().enumerate() {
        let (head, root, up, m, _) = x.handed().await;
        let l = x.lease_of(&second, &m).await;
        let m3 = x
            .call(&second, Some(&m), &x.ch, &head, "aw-third", "report")
            .await;
        x.end(&l).await;
        x.end(&up).await;
        let l = x.lease_of(&third, &m3).await;
        let w = x.watch(&third, 200 + n as i64, &head, Some(&l)).await;
        x.report(&third, &m3, &x.ch, &head).await;
        x.end(&l).await;
        let stop = "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, \
                           canceled_via = 'turn_stop' where id = $1::uuid";
        let leads = async || -> i64 {
            sqlx::query_scalar(
                "select count(*) from wake w join message m on m.id = w.message_id \
                  where w.origin = 'pr_watch_lead' and w.account_id = $1::uuid and m.thread_root_id = $2::uuid",
            )
            .bind(&second.id)
            .bind(&head)
            .fetch_one(&x.pool)
            .await
            .unwrap()
        };
        let mut tx = x.pool.begin().await.unwrap();
        if stop_first {
            sqlx::query(stop)
                .bind(&root)
                .execute(&mut *tx)
                .await
                .unwrap();
            tokio::join!(x.merged(&third, &w), async {
                x.blocked(1).await;
                tx.commit().await.unwrap();
            });
            assert_eq!(leads().await, 0);
        } else {
            // 깨움 행을 넣는 자리에서 세운다 — 잠금은 그 앞에 잡혀 있다.
            sqlx::query("lock table wake in share mode")
                .execute(&mut *tx)
                .await
                .unwrap();
            let marked = async {
                x.blocked(1).await;
                sqlx::query(stop)
                    .bind(&root)
                    .execute(&x.pool)
                    .await
                    .unwrap();
                // 취소가 적힌 때에는 깨움이 이미 보인다 — 뒤의 정리가 닫을 수 있다.
                assert_eq!(leads().await, 1);
            };
            tokio::join!(x.merged(&third, &w), marked, async {
                x.blocked(2).await;
                tx.commit().await.unwrap();
            });
        }
        assert_eq!(x.works_of(&third, "pr_watch").await.len(), n + 1);
    }
}

/// 위임자가 둘일 때 — 담당을 멈추는 정리는 위임을 만든 순서로 잠근다. 깨우는 쪽도 같은 순서라 앞 위임을 기다리는 동안 뒤 위임을 쥐지 않는다.
#[tokio::test]
async fn two_leads_are_locked_in_the_order_a_stop_locks_them() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let other = agent(&x.pool, "aw-other-lead", &x.a.0).await;
    let head = x.say(&x.a, None, "a note").await;
    // id 가 큰 쪽이 먼저 넘긴다 — id 순서로 잠그면 어긋난다.
    let mut leads = [x.bot.clone(), other];
    leads.sort_by(|a, b| b.id.cmp(&a.id));
    let mut calls = Vec::new();
    for lead in &leads {
        let c = x
            .say(&x.a, Some(&head), &format!("@{} go", lead.handle))
            .await;
        let l = x.lease_of(lead, &c).await;
        let m = x
            .call(lead, Some(&c), &x.ch, &head, "aw-second", "report")
            .await;
        x.end(&l).await;
        calls.push((x.delegation_of(&m).await, m));
    }
    let l = x.lease_of(&second, &calls[0].1).await;
    let w = x.watch(&second, 300, &head, Some(&l)).await;
    x.end(&l).await;
    let hold = "select id::text from team_delegation where id = $1::uuid for update";
    let mut tx = x.pool.begin().await.unwrap();
    sqlx::query(hold)
        .bind(&calls[0].0)
        .execute(&mut *tx)
        .await
        .unwrap();
    tokio::join!(x.merged(&second, &w), async {
        x.blocked(1).await;
        sqlx::query("set local lock_timeout = '500ms'")
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query(hold)
            .bind(&calls[1].0)
            .execute(&mut *tx)
            .await
            .expect("뒤 위임은 아직 아무도 쥐지 않았다");
        tx.commit().await.unwrap();
    });
    assert_eq!(x.works_of(&leads[0], "pr_watch_lead").await.len(), 1);
}

/// 잠글 권한이 없어도 트랜잭션은 살아 있고, 취소를 다시 보는 것은 그대로 한다.
#[tokio::test]
async fn without_the_lock_privilege_the_second_look_still_runs() {
    use wake_origin::{LeadLine, WakeOrigin, hold_leads, watch_lead};
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, _, _, child) = x.handed().await;
    x.mark_stopped(&root).await;
    let mut tx = x.pool.begin().await.unwrap();
    sqlx::raw_sql(
        "create role aw_no_lock; grant pg_read_all_data to aw_no_lock; set local role aw_no_lock",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let refused = sqlx::Connection::begin(&mut *tx).await;
    let mut sp = refused.unwrap();
    assert!(
        sqlx::query(wake_origin::HOLD_CALLS_SQL)
            .bind(&x.bot.id)
            .bind(&head)
            .bind(&second.id)
            .execute(&mut *sp)
            .await
            .is_err()
    );
    sp.rollback().await.unwrap();
    let leads = [x.bot.id.clone()];
    hold_leads(&mut tx, &leads, &head, &second.id, &[&child]).await;
    let s = Stamp::for_test(WakeOrigin::PrWatch, Some(&child));
    let line = watch_lead(&mut tx, &s, &second.id, &x.bot.id, &head).await;
    assert_eq!(line, LeadLine::Canceled);
    tx.rollback().await.unwrap();
}

/// 위임 여럿을 잠그는 길들이 겹칠 때(한 길이 앞 위임을, 다른 길이 뒤 위임을 쥐는 때)를 만든다.
impl World {
    /// 교착을 남보다 먼저 알아채는 연결들 — 서로 물면 늘 이쪽이 끊긴다. 끊긴 정리는 통째로 되돌아가므로 결과로 드러난다.
    async fn quick(&self) -> PgPool {
        let opts = (*self.pool.connect_options()).clone();
        // 색인·해시·병합 조인을 쓰지 않아, 순서를 정하지 않은 문장은 표에 놓인 순서로 잠근다.
        PgPool::connect_with(opts.options([
            ("deadlock_timeout", "50ms"),
            ("enable_indexscan", "off"),
            ("enable_bitmapscan", "off"),
            ("enable_hashjoin", "off"),
            ("enable_mergejoin", "off"),
        ]))
        .await
        .unwrap()
    }

    /// 줄 하나를 쥔 연결 — `first`, `second` 가 차례로 줄을 선 뒤 놓는다.
    async fn cross<A, B>(
        &self,
        hold: &'static str,
        id: &str,
        first: impl Future<Output = A>,
        second: impl Future<Output = B>,
    ) -> (A, B) {
        let mut tx = self.pool.begin().await.unwrap();
        sqlx::query(hold).bind(id).execute(&mut *tx).await.unwrap();
        let (a, b, ()) = tokio::join!(
            first,
            async {
                self.blocked(1).await;
                second.await
            },
            async {
                self.blocked(2).await;
                tx.commit().await.unwrap();
            }
        );
        (a, b)
    }

    /// 위임 `d` 의 담당마다 결말(열림은 `-`) — 담당 이름 순서로.
    async fn outcomes(&self, d: &str) -> Vec<String> {
        sqlx::query_scalar(
            "select coalesce(i.outcome, '-') from team_delegation_item i \
               join account a on a.id = i.delegate_account_id where i.delegation_id = $1::uuid order by a.handle",
        )
        .bind(d)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// `who` 가 이 스레드에서 낸 위임을 닫는 도구를 부른다 — 답.
    async fn close_all(&self, who: &Account, root: &str) -> String {
        let writes = harkroom_server::core::mcp::writes::McpWrites {
            delegation: Some(self.quick().await),
            ..Default::default()
        };
        let args = json!({ "threadRootId": root });
        harkroom_server::core::mcp::writes::answer(
            &self.pool,
            &writes,
            who,
            "delegation.close",
            &args,
            false,
            None,
            None,
        )
        .await
        .flatten()
        .expect("closed")
    }
}

const HOLD_CALL: &str = "select id from team_delegation where id = $1::uuid for update";

/// 멈춘 에이전트가 앞 위임의 위임자이면서 뒤 위임의 담당일 때 — 큐 감시의 끝과 겹쳐도 둘 다 닫힌다.
#[tokio::test]
async fn a_stop_locks_what_it_gave_and_what_it_got_in_one_order() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let middle = agent(&x.pool, "aw-middle", &x.a.0).await;
    let head = x.say(&x.a, None, "a note").await;
    // 앞 위임: middle → second. 뒤 위임: bot → middle, second.
    let c = x.say(&x.a, Some(&head), "@aw-middle go").await;
    let l = x.lease_of(&middle, &c).await;
    let m = x
        .call(&middle, Some(&c), &x.ch, &head, "aw-second", "report")
        .await;
    x.end(&l).await;
    let gave = x.delegation_of(&m).await;
    let l = x.lease_of(&second, &m).await;
    let w = x.watch(&second, 301, &head, Some(&l)).await;
    x.end(&l).await;
    let c = x.say(&x.a, Some(&head), "@aw-bot go").await;
    let l = x.lease_of(&x.bot, &c).await;
    let args = json!({ "channelId": x.ch, "threadRootId": head, "body": "please",
        "to": ["aw-middle", "aw-second"], "expect": "report" });
    let out = answer_call(&x.st, &x.bot, &args, Some(&c), None, true, true)
        .await
        .expect("call not posted");
    let m = x.last_post(&x.bot, &head, &out).await;
    x.end(&l).await;
    let got = x.delegation_of(&m).await;

    let quick = x.quick().await;
    x.cross(
        HOLD_CALL,
        &got,
        settle_canceled_turn(&quick, &head, &middle.id, ""),
        x.merged(&second, &w),
    )
    .await;
    assert_eq!(x.outcomes(&gave).await, ["canceled"]);
    // 뒤 위임은 멈춘 에이전트의 몫만 닫힌다.
    assert_eq!(x.outcomes(&got).await, ["canceled", "-"]);
}

/// 위임자가 위임 여럿을 한 번에 닫을 때 — 뒤 위임이 표의 앞자리에 있어도 큐 감시의 끝과 서로 물지 않는다.
#[tokio::test]
async fn closing_several_calls_locks_them_in_the_order_they_were_made() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let head = x.say(&x.a, None, "a note").await;
    let c = x.say(&x.a, Some(&head), "@aw-bot go").await;
    let l = x.lease_of(&x.bot, &c).await;
    // 위임 둘 다 — aw-second 는 보고했고 다른 담당은 열려 있다(아직 다 닫히지 않은 위임).
    let mut calls = Vec::new();
    let mut watch = String::new();
    for other in ["aw-third", "aw-fourth"] {
        agent(&x.pool, other, &x.a.0).await;
        let args = json!({ "channelId": x.ch, "threadRootId": head, "body": "please",
            "to": ["aw-second", other], "expect": "report" });
        let out = answer_call(&x.st, &x.bot, &args, Some(&c), None, true, true)
            .await
            .expect("call not posted");
        let m = x.last_post(&x.bot, &head, &out).await;
        let s = x.lease_of(&second, &m).await;
        if watch.is_empty() {
            watch = x.watch(&second, 302, &head, Some(&s)).await;
        }
        x.report(&second, &m, &x.ch, &head).await;
        x.end(&s).await;
        calls.push(x.delegation_of(&m).await);
    }
    x.end(&l).await;
    for d in &calls {
        let mut now = x.outcomes(d).await;
        now.sort();
        assert_eq!(now, ["-", "reported"]);
    }
    // 앞 위임의 줄을 표에서 뒤 위임보다 뒤로 옮긴다 — 순서를 정하지 않은 문장은 뒤 위임부터 잠근다.
    let mut behind = false;
    for _ in 0..50 {
        sqlx::query("update team_delegation set notified_at = notified_at where id = $1::uuid")
            .bind(&calls[0])
            .execute(&x.pool)
            .await
            .unwrap();
        behind = sqlx::query_scalar(
            "select a.ctid > b.ctid from team_delegation a, team_delegation b where a.id = $1::uuid and b.id = $2::uuid",
        )
        .bind(&calls[0])
        .bind(&calls[1])
        .fetch_one(&x.pool)
        .await
        .unwrap();
        if behind {
            break;
        }
    }
    assert!(behind);

    // 감시의 끝이 앞 위임에서 기다리는 사이에 닫는다 — 거꾸로면 감시의 끝이 위임보다 앞의 의무 줄에서 기다려 겹치지 않는다.
    let ((), out) = x
        .cross(
            HOLD_CALL,
            &calls[0],
            x.merged(&second, &watch),
            x.close_all(&x.bot, &head),
        )
        .await;
    assert!(out.contains("closed"), "{out}");
    for d in &calls {
        assert_eq!(x.outcomes(d).await, ["closed", "closed"]);
    }
}

/// 위임자가 닫는 것과 담당을 멈추는 것이 같은 위임에서 겹칠 때 — 둘 다 위임을 먼저 잠근다.
#[tokio::test]
async fn closing_a_call_and_stopping_its_delegate_take_turns() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, _, m, _) = x.handed().await;
    let d = x.delegation_of(&m).await;
    let (out, _) = x
        .cross(
            "select 1 from team_delegation_item where delegation_id = $1::uuid for update",
            &d,
            x.close_all(&x.bot, &head),
            settle_canceled_turn(&x.pool, &head, &second.id, ""),
        )
        .await;
    assert!(out.contains("closed"), "{out}");
    assert_eq!(x.outcomes(&d).await, ["closed"]);
}

const HOLD_ITEM: &str =
    "select 1 from team_delegation_item where delegation_id = $1::uuid for update";

/// 위임자가 닫는 사이에 담당이 그 위임 아래로 다른 에이전트를 부를 때 — 닫기도 부름도 선다.
#[tokio::test]
async fn closing_a_call_does_not_block_a_call_made_under_it() {
    let Some(x) = world().await else { return };
    // 부른 이가 하던 위임을 새 위임의 부모로 적는다.
    harkroom_server::core::call_parent::enable_write();
    let second = x.agent_named("aw-second").await;
    agent(&x.pool, "aw-third", &x.a.0).await;
    let (head, _, _, m, _) = x.handed().await;
    let d = x.delegation_of(&m).await;
    let l = x.lease_of(&second, &m).await;
    let (under, out) = x
        .cross(
            HOLD_ITEM,
            &d,
            x.call(&second, Some(&m), &x.ch, &head, "aw-third", "report"),
            x.close_all(&x.bot, &head),
        )
        .await;
    x.end(&l).await;
    assert!(out.contains("closed"), "{out}");
    assert_eq!(x.outcomes(&d).await, ["closed"]);
    let under = x.delegation_of(&under).await;
    assert_eq!(x.outcomes(&under).await, ["-"]);
    let parent: Option<String> = sqlx::query_scalar(
        "select parent_delegation_id::text from team_delegation where id = $1::uuid",
    )
    .bind(&under)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(parent.as_deref(), Some(d.as_str()));
}

/// 위임자가 닫는 사이에 같은 담당을 다시 부를 때 — 앞 위임은 닫히고 닫기도 부름도 선다.
#[tokio::test]
async fn closing_a_call_and_calling_the_same_delegate_again_take_turns() {
    let Some(x) = world().await else { return };
    let (head, _, _, m, _) = x.handed().await;
    let d = x.delegation_of(&m).await;
    let ((again, _), out) = x
        .cross(
            HOLD_ITEM,
            &d,
            x.again(&head, "report"),
            x.close_all(&x.bot, &head),
        )
        .await;
    assert!(out.contains("closed"), "{out}");
    assert_eq!(x.outcomes(&d).await, ["closed"]);
    x.delegation_of(&again).await;
}

/// 같은 담당을 다시 부르는 것과 그 담당을 멈추는 것이 겹칠 때 — 앞 위임은 대체되고, 멈춘 담당의 새 위임은 열린 채 남지 않는다.
#[tokio::test]
async fn calling_a_delegate_again_and_stopping_it_take_turns() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, _, m, _) = x.handed().await;
    let d = x.delegation_of(&m).await;
    let quick = x.quick().await;
    let ((again, _), _) = x
        .cross(
            HOLD_ITEM,
            &d,
            x.again(&head, "report"),
            settle_canceled_turn(&quick, &head, &second.id, ""),
        )
        .await;
    assert_eq!(x.outcomes(&d).await, ["closed"]);
    let again = x.delegation_of(&again).await;
    assert_eq!(x.outcomes(&again).await, ["canceled"]);
}

/// 부름과 멈춤이 겹치는 장면 — `aw-bot` 이 `aw-second` 에게 넘겼고, `aw-second` 가 그 일을 하는 턴에서 `aw-third` 를 부른다.
struct Calling {
    head: String,
    second: Account,
    /// `aw-second` 의 턴을 깨운 위임 글, 그 위임, 그 일.
    cause: String,
    got: String,
    work: String,
    /// 새 부름이 대체할 앞 위임.
    before: Option<String>,
}

impl World {
    async fn calling(&self, again: bool) -> Calling {
        // 부른 이가 하던 위임을 새 위임의 부모로 적는다.
        harkroom_server::core::call_parent::enable_write();
        let second = self.agent_named("aw-second").await;
        agent(&self.pool, "aw-third", &self.a.0).await;
        let (head, _, _, cause, work) = self.handed().await;
        let got = self.delegation_of(&cause).await;
        self.lease_of(&second, &cause).await;
        let mut before = None;
        if again {
            let m = self
                .call(&second, Some(&cause), &self.ch, &head, "aw-third", "report")
                .await;
            before = Some(self.delegation_of(&m).await);
        }
        Calling {
            head,
            second,
            cause,
            got,
            work,
            before,
        }
    }

    /// `who` 가 원인 글 `cause` 의 턴에서 `aw-third` 를 부른 답.
    async fn calls_third(&self, who: &Account, head: &str, cause: &str) -> String {
        let args = json!({ "channelId": self.ch, "threadRootId": head, "body": "late",
            "to": ["aw-third"], "expect": "report" });
        answer_call(&self.st, who, &args, Some(cause), None, true, true)
            .await
            .expect("no answer")
    }

    /// 그 에이전트가 이 스레드에서 넘긴 위임의 열린 의무 수.
    async fn open_led(&self, who: &Account, head: &str) -> i64 {
        sqlx::query_scalar(
            "select count(*) from team_delegation d join team_delegation_item i on i.delegation_id = d.id \
              where d.lead_account_id = $1::uuid and d.thread_root_id = $2::uuid and i.outcome is null",
        )
        .bind(&who.id)
        .bind(head)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 그 에이전트가 이 스레드에 쓴 글 수.
    async fn posts(&self, who: &Account, head: &str) -> i64 {
        sqlx::query_scalar(
            "select count(*) from message where author_id = $1::uuid and thread_root_id = $2::uuid",
        )
        .bind(&who.id)
        .bind(head)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 넘긴 쪽이 그 위임의 결말로 깬 줄 수.
    async fn told(&self, who: &Account, m: &str) -> i64 {
        sqlx::query_scalar(
            "select count(*) from wake where account_id = $1::uuid and message_id = $2::uuid and reason = 'delegation_done'",
        )
        .bind(&who.id)
        .bind(m)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

fn refused(out: &str) {
    assert!(out.contains("turn_stopped"), "{out}");
}

fn stood(out: &str) {
    assert!(!out.contains("isError\":true"), "{out}");
}

/// 부르는 중인 에이전트를 멈춘다 — 부름이 먼저 끝나고, 받은 일도 방금 건 부름도 열린 채 남지 않는다. 앞 부름은 대체된다.
async fn stop_a_caller_mid_call(again: bool) {
    let Some(x) = world().await else { return };
    let c = x.calling(again).await;
    let quick = x.quick().await;
    let (out, settled) = x
        .cross(
            HOLD_ITEM,
            &c.got,
            x.calls_third(&c.second, &c.head, &c.cause),
            settle_canceled_turn(&quick, &c.head, &c.second.id, ""),
        )
        .await;
    stood(&out);
    assert_eq!(x.outcomes(&c.got).await, ["canceled"]);
    assert_eq!(x.open_led(&c.second, &c.head).await, 0);
    if let Some(b) = &c.before {
        assert_eq!(x.outcomes(b).await, ["closed"]);
    }
    assert_eq!(settled.woke, std::slice::from_ref(&x.bot.id));
    assert_eq!(x.told(&x.bot, &c.cause).await, 1);
}

#[tokio::test]
async fn stopping_a_caller_mid_call_leaves_nothing_open() {
    stop_a_caller_mid_call(false).await;
}

#[tokio::test]
async fn stopping_a_caller_mid_call_leaves_nothing_open_when_it_calls_again() {
    stop_a_caller_mid_call(true).await;
}

/// 멈춤이 먼저면 뒤따른 부름은 아무것도 쓰지 않는다 — 그 턴의 임대가 이미 끝났어도 같다.
async fn call_after_the_caller_is_stopped(again: bool, ended: bool) {
    let Some(x) = world().await else { return };
    let c = x.calling(again).await;
    if ended {
        x.run(
            "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid",
            &[&c.second.id],
        )
        .await;
    }
    let before = x.posts(&c.second, &c.head).await;
    let (_, out) = x
        .cross(
            HOLD_ITEM,
            &c.got,
            settle_canceled_turn(&x.pool, &c.head, &c.second.id, ""),
            x.calls_third(&c.second, &c.head, &c.cause),
        )
        .await;
    refused(&out);
    assert_eq!(x.posts(&c.second, &c.head).await, before);
    assert_eq!(x.outcomes(&c.got).await, ["canceled"]);
    assert_eq!(x.open_led(&c.second, &c.head).await, 0);
}

#[tokio::test]
async fn a_call_after_the_caller_is_stopped_is_refused() {
    call_after_the_caller_is_stopped(false, false).await;
}

#[tokio::test]
async fn a_call_again_after_the_caller_is_stopped_is_refused() {
    call_after_the_caller_is_stopped(true, true).await;
}

/// 위임자를 멈추는 사이에 담당이 부른다 — 부름이 먼저면 아래로 전하는 멈춤이 새 부름까지 닫는다.
#[tokio::test]
async fn stopping_the_lead_mid_call_reaches_the_new_call() {
    use harkroom_server::core::{cancel_down, relay::RelayHub};
    let Some(x) = world().await else { return };
    // 스위치는 처음 읽힐 때 한 번만 읽힌다 — 시험마다 프로세스가 따로다.
    unsafe { std::env::set_var("HARKROOM_CANCEL_DOWN", "on") };
    let c = x.calling(false).await;
    // 위임자의 작업 아래에 그 위임의 작업이 있다.
    let up: String = sqlx::query_scalar(
        "with n as (select gen_random_uuid() as id) \
         insert into work (id, channel_id, thread_root_id, root_id, assignee_account_id) \
         select n.id, $1::uuid, $2::uuid, n.id, $3::uuid from n returning id::text",
    )
    .bind(&x.ch)
    .bind(&c.head)
    .bind(&x.bot.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    x.run(
        "insert into work (parent_id, root_id, channel_id, thread_root_id, assignee_account_id, delegation_id) \
         values ($1::uuid, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid)",
        &[&up, &x.ch, &c.head, &c.second.id, &c.got],
    )
    .await;
    let led = cancel_down::led_open(&x.pool, &x.bot.id, &x.ch, &c.head, &up).await;
    assert_eq!(led.ids, std::slice::from_ref(&c.got));
    let quick = x.quick().await;
    let (out, _) = x
        .cross(
            HOLD_ITEM,
            &c.got,
            x.calls_third(&c.second, &c.head, &c.cause),
            settle_canceled_turn(&quick, &c.head, &x.bot.id, ""),
        )
        .await;
    stood(&out);
    assert_eq!(x.outcomes(&c.got).await, ["canceled"]);
    assert_eq!(x.open_led(&c.second, &c.head).await, 1);
    let by = cancel_down::By {
        id: &x.a.0.id,
        handle: &x.a.0.handle,
        ip: None,
        requester: false,
        mention: true,
    };
    cancel_down::run(&RelayHub::new(None), &x.pool, by, &x.bot.id, &c.head, led).await;
    assert_eq!(x.open_led(&c.second, &c.head).await, 0);
}

/// 위임자의 멈춤이 먼저면 담당의 뒤따른 부름도 서지 않는다.
#[tokio::test]
async fn a_call_after_the_lead_is_stopped_is_refused() {
    let Some(x) = world().await else { return };
    let c = x.calling(false).await;
    let (_, out) = x
        .cross(
            HOLD_ITEM,
            &c.got,
            settle_canceled_turn(&x.pool, &c.head, &x.bot.id, ""),
            x.calls_third(&c.second, &c.head, &c.cause),
        )
        .await;
    refused(&out);
    assert_eq!(x.outcomes(&c.got).await, ["canceled"]);
    assert_eq!(x.open_led(&c.second, &c.head).await, 0);
}

/// 사람이 시킨 턴 — 멈추면 그 턴의 부름은 서지 않고, 멈추기 전에 세운 카드의 답으로 다시 깬 턴의 부름은 선다.
#[tokio::test]
async fn an_answer_after_a_stop_may_call_again() {
    let Some(x) = world().await else { return };
    agent(&x.pool, "aw-third", &x.a.0).await;
    let (head, work, l) = x.started(&x.a, None).await;
    let card = x.ask(&head, &head).await;
    assert_eq!(x.stop(&x.bot, &head, &head).await, None);
    settle_canceled_turn(&x.pool, &head, &x.bot.id, "").await;
    let before = x.posts(&x.bot, &head).await;
    refused(&x.calls_third(&x.bot, &head, &head).await);
    x.end(&l).await;
    refused(&x.calls_third(&x.bot, &head, &head).await);
    assert_eq!(x.posts(&x.bot, &head).await, before);

    x.answer(&card, &x.a.0.id).await;
    x.lease(&card).await;
    assert_eq!(x.turn(&card).await, Some(work));
    stood(&x.calls_third(&x.bot, &head, &card).await);
    assert_eq!(x.open_led(&x.bot, &head).await, 1);
}

/// 거절은 멈춤에만이다 — 위임자가 닫은 일의 턴, 멈춤 뒤에 받은 임대의 턴, 임대를 모르는 부름은 선다.
#[tokio::test]
async fn only_a_stop_during_the_turn_refuses_its_calls() {
    let Some(x) = world().await else { return };
    let c = x.calling(false).await;
    x.outcome(&c.got, "closed", Some("delegator_close")).await;
    stood(&x.calls_third(&c.second, &c.head, &c.cause).await);
    // 의무가 취소됐고 일에도 취소가 적혔지만 둘 다 이 임대보다 앞이다.
    x.outcome(&c.got, "canceled", None).await;
    x.mark_stopped(&c.work).await;
    refused(&x.calls_third(&c.second, &c.head, &c.cause).await);
    x.run(
        "update secret_turn_lease set created_at = now() where agent_id = $1::uuid",
        &[&c.second.id],
    )
    .await;
    stood(&x.calls_third(&c.second, &c.head, &c.cause).await);
    x.outcome(&c.got, "canceled", None).await;
    refused(&x.calls_third(&c.second, &c.head, &c.cause).await);
    // 일이 안 적힌 임대는 원인 글의 위임으로 찾는다.
    x.run(
        "update secret_turn_lease set auth_work_id = null where agent_id = $1::uuid",
        &[&c.second.id],
    )
    .await;
    refused(&x.calls_third(&c.second, &c.head, &c.cause).await);
    x.run(
        "delete from secret_turn_lease where agent_id = $1::uuid",
        &[&c.second.id],
    )
    .await;
    stood(&x.calls_third(&c.second, &c.head, &c.cause).await);
}

/// 담당의 보고로 다시 깬 턴 — 원인 글은 내가 받은 위임의 글이 아니다. 그 턴의 일로 받은 위임을 찾는다.
#[tokio::test]
async fn a_turn_woken_by_a_report_is_refused_after_a_stop() {
    let Some(x) = world().await else { return };
    let c = x.calling(true).await;
    let third = x.agent_named("aw-third").await;
    let given: String =
        sqlx::query_scalar("select message_id::text from team_delegation where id = $1::uuid")
            .bind(c.before.as_ref().unwrap())
            .fetch_one(&x.pool)
            .await
            .unwrap();
    x.run(
        "update secret_turn_lease set ended_at = now() where agent_id = $1::uuid",
        &[&c.second.id],
    )
    .await;
    x.lease_of(&third, &given).await;
    x.report(&third, &given, &x.ch, &c.head).await;
    x.lease_of(&c.second, &given).await;
    settle_canceled_turn(&x.pool, &c.head, &c.second.id, "").await;
    refused(&x.calls_third(&c.second, &c.head, &given).await);
    assert_eq!(x.open_led(&c.second, &c.head).await, 0);
}

/// 러너가 스스로 올리는 실패 글(원인 헤더 없이 `mentionId` 만)로 깬 위임자의 도우미.
impl World {
    /// bot 이 머리인 스레드에서 `who` 가 시킨 bot 의 턴이 second 에게 맡겼다 — (머리, bot 의 일, 위임 글).
    async fn led(&self, who: &(Account, String), head: Option<&str>) -> (String, String, String) {
        let (task, root, l) = self.started(who, None).await;
        let head = match head {
            Some(h) => h.to_owned(),
            None => self.head_by(&self.bot, &task).await,
        };
        let m = self
            .call(
                &self.bot,
                Some(&task),
                &self.ch,
                &head,
                "aw-second",
                "report",
            )
            .await;
        self.end(&l).await;
        (head, root, m)
    }

    /// `who` 의 러너가 `mention` 으로 돈 턴의 실패를 스스로 알린다 — 그 글 id.
    async fn tells_failure(
        &self,
        st: &PostState,
        who: &Account,
        head: &str,
        mention: &str,
        code: Option<&str>,
        (cause, turn, operator): (Option<&str>, Option<&str>, bool),
    ) -> String {
        let mut args = json!({ "channelId": self.ch, "threadRootId": head, "body": "will retry",
            "retryable": true, "mentionId": mention });
        if let Some(c) = code {
            args["code"] = json!(c);
        }
        let before = self.posts_by(who).await;
        let out = answer_fail(st, who, &args, cause, turn, operator)
            .await
            .expect("fail not posted");
        assert_eq!(self.posts_by(who).await, before + 1, "{out}");
        self.last_post(who, head, &out).await
    }

    async fn posts_by(&self, who: &Account) -> i64 {
        sqlx::query_scalar("select count(*) from message where author_id = $1::uuid")
            .bind(&who.id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// 러너가 스스로 올린 실패 글에는 원인 헤더가 없다.
const BY_RUNNER: (Option<&str>, Option<&str>, bool) = (None, None, true);

/// 러너가 스스로 올린 실패 글로 깬 위임자는 자기 일로 돈다 — 첫 실패도, 실패로 닫힌 뒤 다시 돈 턴의 실패도, 소식보다 먼저 임대를 받아도,
/// 같은 글이 소식으로도 실려도.
#[tokio::test]
async fn a_failure_told_by_the_runner_returns_the_lead_to_its_own_work() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    x.grant(&x.bot).await;
    let (head, root, m) = x.led(&x.a, None).await;
    let l = x.lease_of(&second, &m).await;
    let first = x
        .tells_failure(&x.st, &second, &head, &m, None, BY_RUNNER)
        .await;
    let own = Some(root.clone());
    assert_eq!(x.stamped(&first, &x.bot, "thread_reply").await, own);
    // 소식이 서기 전에 받은 임대.
    let lead = x.lease(&first).await;
    assert_eq!(x.turn(&first).await, own);
    assert_eq!(x.judged(&x.bot, &lead).await.0, None);
    x.end(&lead).await;

    let outcome: Option<String> = sqlx::query_scalar(
        "select outcome from team_delegation_item where delegation_id = $1::uuid",
    )
    .bind(x.delegation_of(&m).await)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    assert_eq!(outcome.as_deref(), Some("failed"));
    // 끝난 지 얼마 안 된 턴이어도 된다.
    x.end(&l).await;
    let again = x
        .tells_failure(&x.st, &second, &head, &m, None, BY_RUNNER)
        .await;
    assert_eq!(x.stamped(&again, &x.bot, "thread_reply").await, own);
    x.run(
        "update team_delegation_item set update_pending_message_id = $2::uuid, \
                update_pending_at = now() - interval '2 minutes' where delegation_id = $1::uuid",
        &[&x.delegation_of(&m).await, &again],
    )
    .await;
    sweep(&x.pool, true).await.unwrap();
    assert_eq!(x.stamped(&again, &x.bot, "delegation_update").await, own);
    let lead = x.lease(&again).await;
    assert_eq!(x.turn(&again).await, own);
    x.end(&lead).await;
}

/// 그 턴이나 위임이 멈췄거나, 어느 턴의 실패인지·누구의 일인지 하나로 정해지지 않으면 비운다. 글은 그대로 선다.
#[tokio::test]
async fn a_failure_told_by_the_runner_is_blank_when_anything_is_unclear() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    const TURN: &str = "00000000-0000-4000-8000-000000000003";
    for (name, want) in [
        ("plain", true),
        ("ended nine minutes ago", true),
        ("ended eleven minutes ago", false),
        ("another lease without a work", false),
        ("another lease of the same work", true),
        ("told as canceled", false),
        ("with a cause header", false),
        ("with a turn header", false),
        ("not through the operator", false),
        ("the delegate was stopped", false),
        ("the lead was stopped", false),
        ("the piece was stopped", false),
        ("the duty was canceled", false),
        ("closed by the lead after a report", false),
        ("closed by the lead without a report", false),
        ("another thread's turn", false),
        ("a later piece was stopped", false),
        ("a later failed piece of another person", false),
        ("a later failed piece of the same person", true),
    ] {
        let (mut head, root, m) = x.led(&x.a, None).await;
        let l = x.lease_of(&second, &m).await;
        x.end(&l).await;
        let d = x.delegation_of(&m).await;
        let here = json!({ "channelId": x.ch, "threadRootId": head });
        let mut code = None;
        let mut by = BY_RUNNER;
        match name {
            "ended nine minutes ago" | "ended eleven minutes ago" => {
                let ago = if want { "9 minutes" } else { "11 minutes" };
                x.run(
                    "update secret_turn_lease set ended_at = now() - $2::interval where id = $1::uuid",
                    &[&l, ago],
                )
                .await;
            }
            "another lease without a work" | "another lease of the same work" => {
                x.run(
                    "insert into secret_turn_lease select (jsonb_populate_record(s, jsonb_build_object(\
                        'id', gen_random_uuid(), 'token_hash', md5(random()::text), \
                        'auth_work_id', case when $2 = 'keep' then s.auth_work_id end, \
                        'created_at', s.created_at - interval '1 minute'))).* \
                       from secret_turn_lease s where s.id = $1::uuid",
                    &[&l, if want { "keep" } else { "drop" }],
                )
                .await;
            }
            // 서버에 멈춘 기록이 없어 표지가 떼여도 멈춤이라고 알린 글이다.
            "told as canceled" => code = Some("canceled"),
            "with a cause header" => by.0 = Some(&m),
            "with a turn header" => by.1 = Some(TURN),
            "not through the operator" => by.2 = false,
            "the delegate was stopped" => x.stop_line(&second, here, "0 seconds").await,
            "the lead was stopped" => x.stop_line(&x.bot, here, "0 seconds").await,
            "the piece was stopped" => {
                x.run(
                    "update auth_work set canceled_at = now(), canceled_by_account_id = requester_account_id, \
                            canceled_via = 'turn_stop' where delegation_id = $1::uuid",
                    &[&d],
                )
                .await;
            }
            "the duty was canceled" => x.settled(&d, &second, "canceled").await,
            "closed by the lead after a report" => x.ended_by_post(&d, &second, "closed").await,
            "closed by the lead without a report" => {
                x.run(
                    "update team_delegation_item set outcome = 'closed', closed_reason = 'delegator_close', \
                            closed_at = now() where delegation_id = $1::uuid",
                    &[&d],
                )
                .await;
            }
            "another thread's turn" => head = x.led(&x.a, None).await.0,
            "a later piece was stopped"
            | "a later failed piece of another person"
            | "a later failed piece of the same person" => {
                x.tells_failure(&x.st, &second, &head, &m, None, BY_RUNNER)
                    .await;
                let who = if name.contains("another person") {
                    &x.b
                } else {
                    &x.a
                };
                let (_, _, later) = x.led(who, Some(&head)).await;
                if name.contains("stopped") {
                    let d = x.delegation_of(&later).await;
                    x.settled(&d, &second, "canceled").await;
                } else {
                    x.fails(&second, &later, &head).await;
                }
            }
            _ => {}
        }
        let f = x.tells_failure(&x.st, &second, &head, &m, code, by).await;
        assert_eq!(
            x.stamped(&f, &x.bot, "thread_reply").await,
            want.then_some(root),
            "{name}"
        );
    }
}

/// 스레드 머리 주인이 직접 맡긴 담당의 실패만 잇는다 — 두 단계 아래 담당의 실패 글로는 잇지 않는다.
#[tokio::test]
async fn a_failure_told_from_further_down_is_blank() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let b = x.below(&second, &third).await;
    let l = x.lease_of(&third, &b.passed).await;
    let f = x
        .tells_failure(&x.st, &third, &b.head, &b.passed, None, BY_RUNNER)
        .await;
    x.end(&l).await;
    assert_eq!(x.stamped(&f, &x.bot, "thread_reply").await, None);
}

/// 판정을 못 읽거나 잠금을 못 얻어도 실패 글과 깨움은 서고, 일만 빈다.
#[tokio::test]
async fn a_failure_post_stands_when_its_work_cannot_be_read() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, m) = x.led(&x.a, None).await;
    let l = x.lease_of(&second, &m).await;
    x.tells_failure(&x.st, &second, &head, &m, None, BY_RUNNER)
        .await;
    x.end(&l).await;

    let url = std::env::var("HARKROOM_TEST_DATABASE_URL").unwrap();
    let short = url
        .parse::<sqlx::postgres::PgConnectOptions>()
        .unwrap()
        .options([("lock_timeout", "300ms")]);
    let pool = PgPool::connect_with(short).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let mut hold = x.pool.begin().await.unwrap();
    sqlx::query("select 1 from team_delegation_item where delegation_id = $1::uuid for update")
        .bind(x.delegation_of(&m).await)
        .execute(&mut *hold)
        .await
        .unwrap();
    let f = x
        .tells_failure(&st, &second, &head, &m, None, BY_RUNNER)
        .await;
    assert_eq!(x.stamped(&f, &x.bot, "thread_reply").await, None, "locked");
    hold.rollback().await.unwrap();

    let f = x
        .tells_failure(&st, &second, &head, &m, None, BY_RUNNER)
        .await;
    assert_eq!(x.stamped(&f, &x.bot, "thread_reply").await, Some(root));

    x.run("alter table audit_log rename to audit_log_away", &[])
        .await;
    let f = x
        .tells_failure(&st, &second, &head, &m, None, BY_RUNNER)
        .await;
    assert_eq!(x.stamped(&f, &x.bot, "thread_reply").await, None, "unread");
}

/// 실패 글이 위임자의 닫기나 위임자를 멈춘 뒤의 정리와 겹쳐도 셋 다 선다 — 실패가 먼저면 위임자의 일을 적고, 나중이면 비운다.
#[tokio::test]
async fn a_failure_post_takes_turns_with_closing_and_stopping() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let quick = x.quick().await;
    let st = PostState {
        read: quick.clone(),
        write: quick.clone(),
        implicit_ok: true,
    };
    for (stop, failure_first) in [(false, true), (false, false), (true, true), (true, false)] {
        let (head, root, m) = x.led(&x.a, None).await;
        let l = x.lease_of(&second, &m).await;
        let d = x.delegation_of(&m).await;
        let tells = x.tells_failure(&st, &second, &head, &m, None, BY_RUNNER);
        let other = async {
            if stop {
                settle_canceled_turn(&x.pool, &head, &x.bot.id, "").await;
            } else {
                let out = x.close_all(&x.bot, &head).await;
                assert!(out.contains("closed"), "{out}");
            }
        };
        let f = if failure_first {
            x.cross(HOLD_ITEM, &d, tells, other).await.0
        } else {
            x.cross(HOLD_ITEM, &d, other, tells).await.1
        };
        x.end(&l).await;
        let name = format!("stop {stop}, failure first {failure_first}");
        let ended = match (failure_first, stop) {
            (true, _) => "failed",
            (false, true) => "canceled",
            (false, false) => "closed",
        };
        assert_eq!(x.outcomes(&d).await, [ended], "{name}");
        assert_eq!(
            x.stamped(&f, &x.bot, "thread_reply").await,
            failure_first.then_some(root),
            "{name}"
        );
    }
}

/// 담당에게 열린 위임이 여럿이어도 실패 글은 만든 순서로 잠근다 — 여럿을 한 번에 닫는 위임자와 겹쳐도 둘 다 선다.
#[tokio::test]
async fn a_failure_post_locks_every_open_duty_in_the_order_they_were_made() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let quick = x.quick().await;
    let st = PostState {
        read: quick.clone(),
        write: quick.clone(),
        implicit_ok: true,
    };
    let (head, _, m) = x.led(&x.a, None).await;
    let l = x.lease_of(&second, &m).await;
    let d = x.delegation_of(&m).await;
    // 앞서 만든, 같은 담당의 열린 위임 하나 더.
    let note = x.say(&x.a, Some(&head), "an earlier note").await;
    let earlier: String = sqlx::query_scalar(
        "insert into team_delegation (message_id, lead_account_id, channel_id, thread_root_id, kind, deadline_at, created_at) \
         select $2::uuid, lead_account_id, channel_id, thread_root_id, kind, deadline_at, created_at - interval '1 minute' \
           from team_delegation where id = $1::uuid returning id::text",
    )
    .bind(&d)
    .bind(&note)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    x.run(
        "insert into team_delegation_item (delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
        &[&earlier, &second.id],
    )
    .await;
    let (_, out) = x
        .cross(
            HOLD_ITEM,
            &d,
            x.tells_failure(&st, &second, &head, &m, None, BY_RUNNER),
            x.close_all(&x.bot, &head),
        )
        .await;
    x.end(&l).await;
    assert!(out.contains("closed"), "{out}");
    for d in [&earlier, &d] {
        assert_ne!(x.outcomes(d).await, ["-"]);
    }
}

/// 일이 안 적힌 머지 카드의 직접 허락(`core::card_resume`) 도우미.
impl World {
    /// 그 글이 `who` 에게 낸 깨움의 일을 비운다 — 일이 이어지지 않던 때의 행이다.
    async fn cut(&self, msg: &str, who: &Account) {
        self.run(
            "update wake set auth_work_id = null where message_id = $1::uuid and account_id = $2::uuid",
            &[msg, &who.id],
        )
        .await;
    }

    /// bot 이 원인 글 `cause` 로 새로 돌다 머지가 막혀 카드를 세우고 턴을 마친다 — (카드, 요청).
    async fn stuck_merge(&self, root: &str, cause: &str) -> (String, String) {
        let l = self.lease(cause).await;
        let made = self
            .refused_card(&self.bot, &self.ch, root, cause, &l)
            .await;
        self.end(&l).await;
        made
    }

    /// `actor` 가 카드의 [이번 한 번]을 원본에서 누른다(실제 라우트). `via` 를 주면 다른 자리에서 온 허락이고, 라우트가 받지 않는 사람이면 결정과 답을
    /// 그 모양대로 적는다. 돌려주는 값은 깬 턴이 이을 일이다.
    async fn allow_once(
        &self,
        card: &(String, String),
        actor: &(Account, String),
        via: Option<&str>,
    ) -> Option<String> {
        use harkroom_server::core::ask_sync::{AskWake, wake_asker};
        if via.is_none() && actor.0.id == self.a.0.id {
            self.switch_on().await;
            let once = harkroom_server::core::decide_merge_once::check_merge_once_core(&self.pool);
            assert!(once.await);
            let base = self.ask_base().await;
            let (s, _, b) = common::send(
                &base,
                axum::http::Method::POST,
                &format!(
                    "/agents/{}/permission-requests/{}/approve-once",
                    self.bot.id, card.1
                ),
                &[
                    ("authorization", actor.1.as_str()),
                    ("content-type", "application/json"),
                ],
                &json!({ "ghUser": null, "number": 7, "headSha": HEAD }).to_string(),
            )
            .await;
            assert_eq!(s.as_u16(), 200, "{b}");
        } else {
            self.run(
                "update permission_request set status = 'approved_once', decided_by = $2::uuid, decided_at = now() where id = $1::uuid",
                &[&card.1, &actor.0.id],
            )
            .await;
            self.run(
                "update message set meta = jsonb_set(jsonb_set(jsonb_set(meta, '{ask,answeredWith}', '\"approve_once\"'), \
                    '{ask,answeredBy}', to_jsonb($2::text)), '{permissionRequest,decidedVia}', \
                    case when $3 = '' then 'null'::jsonb else jsonb_build_object('kind', $3::text) end) where id = $1::uuid",
                &[&card.0, &actor.0.id, via.unwrap_or_default()],
            )
            .await;
            let mut c = self.pool.acquire().await.unwrap();
            let (bot, by) = (self.bot.id.as_str(), actor.0.id.as_str());
            wake_asker(&mut c, "test", Some(bot), by, &card.0, AskWake::Answered).await;
        }
        self.stamped(&card.0, &self.bot, "ask_answered").await
    }

    fn resuming(&self) {
        harkroom_server::core::card_resume::enable();
        harkroom_server::core::measure::enable(self.pool.clone());
    }

    /// 카드 `card` 의 답이 일을 비운 까닭. 측정은 답 뒤에 따로 적히므로 잠깐 기다린다.
    async fn left_empty(&self, card: &(String, String)) -> String {
        for _ in 0..100 {
            let got: Option<Option<String>> = sqlx::query_scalar(
                "select detail->>'why' from measure_event where kind = 'auth_work.card_resumed' and ref_id = $1",
            )
            .bind(&card.0)
            .fetch_optional(&self.pool)
            .await
            .unwrap();
            if let Some(why) = got {
                return why.unwrap_or_default();
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
        panic!("no measurement for the card");
    }

    /// second 가 원인 글 `piece` 의 턴에서 bot 에게 알린다 — 깨움의 일은 비어 있다.
    async fn notice(&self, second: &Account, piece: &str, head: &str) -> String {
        let note = self
            .call(second, Some(piece), &self.ch, head, "aw-bot", "none")
            .await;
        self.cut(&note, &self.bot).await;
        note
    }

    /// second 가 원인 글 `piece` 의 턴에서 스레드 `mid` 의 third 를 부르고, 그 턴이 스레드 `head` 의 bot 에게 알린다 — 그 글. bot 의 깨움에는 일이 비어
    /// 있고, third 의 턴은 `empty` 면 비었고 아니면 second 의 일이 실려 있다.
    async fn through(
        &self,
        second: &Account,
        third: &Account,
        piece: &str,
        mid: &str,
        head: &str,
        empty: bool,
    ) -> String {
        let on = self
            .call(second, Some(piece), &self.ch, mid, &third.handle, "none")
            .await;
        if empty {
            self.cut(&on, third).await;
        }
        let l = self.lease_of(third, &on).await;
        assert_eq!(self.turn_of(third, &on).await.is_none(), empty);
        let note = self
            .call(third, Some(&on), &self.ch, head, "aw-bot", "none")
            .await;
        self.end(&l).await;
        assert_eq!(self.stamped(&note, &self.bot, "mention").await, None);
        note
    }

    /// A 가 bot 에게 시키고, bot 이 second 에게 맡긴 뒤, second 가 알리는 부름으로 bot 을 부른다 — (머리, bot 의 일, 부른 글, second 의 원인 글).
    /// 부른 글의 깨움에는 일이 비어 있다.
    async fn cut_by_a_notice(&self, second: &Account) -> (String, String, String, String) {
        self.resuming();
        let (head, root, l) = self.started(&self.a, None).await;
        let piece = self
            .call(
                &self.bot,
                Some(&head),
                &self.ch,
                &head,
                "aw-second",
                "report",
            )
            .await;
        self.end(&l).await;
        self.lease_of(second, &piece).await;
        let note = self.notice(second, &piece, &head).await;
        (head, root, note, piece)
    }
}

/// 부름에서 일이 끊긴 턴의 카드를 시킨 사람이 허락하면 원래 하던 일로 돌아간다. 그 뒤 또 비었어도 카드를 거슬러 올라가 다시 찾는다. 카드의 일
/// 장부에는 적지 않는다.
#[tokio::test]
async fn allowing_a_card_without_work_returns_to_the_work_it_came_from() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, note, _) = x.cut_by_a_notice(&second).await;
    let first = x.stuck_merge(&head, &note).await;
    assert_eq!(x.allow_once(&first, &x.a, None).await, Some(root.clone()));
    assert_eq!(x.count("select count(*) from auth_work_card").await, 0);
    x.cut(&first.0, &x.bot).await;
    let next = x.stuck_merge(&head, &first.0).await;
    assert_eq!(x.allow_once(&next, &x.a, None).await, Some(root.clone()));
    // 스스로 건 예약으로 이어진 빈 턴도 같다.
    x.cut(&next.0, &x.bot).await;
    x.lease(&next.0).await;
    let line = x.woken_later(&x.bot, &next.0, &head).await;
    let last = x.stuck_merge(&head, &line).await;
    assert_eq!(x.allow_once(&last, &x.a, None).await, Some(root));
}

/// 원본 카드에서 시킨 사람이 누른 1회 허락만이다 — 거울·묶음·글로 한 허락, 다른 사람의 허락, 1회가 아닌 결정은 비운다.
#[tokio::test]
async fn only_a_direct_allowance_by_the_requester_returns_the_work() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, _, piece) = x.cut_by_a_notice(&second).await;
    for via in ["mirror", "bundle", "chat"] {
        let card = x
            .stuck_merge(&head, &x.notice(&second, &piece, &head).await)
            .await;
        assert_eq!(x.allow_once(&card, &x.a, Some(via)).await, None, "{via}");
    }
    let card = x
        .stuck_merge(&head, &x.notice(&second, &piece, &head).await)
        .await;
    x.run(
        "update permission_request set status = 'granted' where id = $1::uuid",
        &[&card.1],
    )
    .await;
    x.run(
        "update message set meta = jsonb_set(meta, '{ask,answeredBy}', to_jsonb($2::text)) where id = $1::uuid",
        &[&card.0, &x.a.0.id],
    )
    .await;
    let mut c = x.pool.acquire().await.unwrap();
    let other = wake_origin::card_answer(&mut c, &card.0, &x.bot.id, &x.a.0.id).await;
    assert_eq!(other.work(), None);
    let card = x
        .stuck_merge(&head, &x.notice(&second, &piece, &head).await)
        .await;
    assert_eq!(x.allow_once(&card, &x.a, None).await, Some(root));
    let card = x
        .stuck_merge(&head, &x.notice(&second, &piece, &head).await)
        .await;
    assert_eq!(x.allow_once(&card, &x.b, None).await, None);
    // 다른 사람의 답이 이 에이전트를 깨운 스레드가 됐다.
    let card = x
        .stuck_merge(&head, &x.notice(&second, &piece, &head).await)
        .await;
    assert_eq!(x.allow_once(&card, &x.a, None).await, None);
    assert_eq!(x.left_empty(&card).await, "others");
}

/// 두 번 건너온 빈 턴 — 처음 나오는 일이 다른 사람의 것이면 이 스레드에 자기 일이 있어도 잇지 않는다.
#[tokio::test]
async fn a_turn_that_came_from_another_persons_work_stays_empty() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let (head, _, _, _) = x.cut_by_a_notice(&second).await;
    let far = x.say(&x.b, None, "@aw-second look").await;
    x.lease_of(&second, &far).await;
    let on = x
        .call(&second, Some(&far), &x.ch, &far, "aw-third", "none")
        .await;
    x.lease_of(&third, &on).await;
    let on = x
        .call(&third, Some(&on), &x.ch, &head, "aw-bot", "none")
        .await;
    assert_eq!(x.stamped(&on, &x.bot, "mention").await, None);
    let card = x.stuck_merge(&head, &on).await;
    assert_eq!(x.allow_once(&card, &x.a, None).await, None);
    assert_eq!(x.left_empty(&card).await, "other_person");
}

/// 다른 스레드의 턴이 이 스레드에 건 예약으로 깬 빈 턴 — 그 스레드의 일이므로 이 스레드의 일을 붙이지 않는다.
#[tokio::test]
async fn a_reservation_from_another_thread_stays_empty() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, _, _) = x.cut_by_a_notice(&second).await;
    let (other, _, _) = x.started(&x.a, None).await;
    let line = x.woken_later(&x.bot, &other, &head).await;
    x.cut(&line, &x.bot).await;
    let card = x.stuck_merge(&head, &line).await;
    assert_eq!(x.allow_once(&card, &x.a, None).await, None);
    assert_eq!(x.left_empty(&card).await, "no_own_work");
}

/// 처음 시킨 스레드가 둘 섞인 스레드 — 올라가서 정해진 쪽의 일만 잇는다. 더 최근에 하던 다른 쪽 일을 고르지 않는다.
#[tokio::test]
async fn a_thread_with_two_roots_returns_the_one_found_above() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, note, _) = x.cut_by_a_notice(&second).await;
    let far = x.say(&x.a, None, "@aw-second other job").await;
    x.lease_of(&second, &far).await;
    let piece = x
        .call(&second, Some(&far), &x.ch, &head, "aw-bot", "report")
        .await;
    let newer = x.stamped(&piece, &x.bot, "team_delegated").await.unwrap();
    assert_ne!(newer, root);
    let l = x.lease(&piece).await;
    x.end(&l).await;
    let card = x.stuck_merge(&head, &note).await;
    assert_eq!(x.allow_once(&card, &x.a, None).await, Some(root));
}

/// 카드가 선 뒤 허락 전에 사람이 멈춘 기록이 있으면 비운다. 넘긴 쪽의 `turn.cancel` 은 사람이 멈춘 것이 아니다.
#[tokio::test]
async fn a_stop_before_the_allowance_blanks_the_card() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, note, piece) = x.cut_by_a_notice(&second).await;
    let mut line = json!({ "threadRootId": head, "channelId": x.ch, "via": "delegator" });
    let card = x.stuck_merge(&head, &note).await;
    x.person_stop_line(&x.bot, line.clone(), "0 seconds").await;
    assert_eq!(x.allow_once(&card, &x.a, None).await, Some(root));
    let note = x.notice(&second, &piece, &head).await;
    let card = x.stuck_merge(&head, &note).await;
    line.as_object_mut().unwrap().remove("via");
    x.person_stop_line(&x.bot, line, "0 seconds").await;
    assert_eq!(x.allow_once(&card, &x.a, None).await, None);
    assert_eq!(x.left_empty(&card).await, "person_stopped");
}

/// 올라가서 찾은 일이 멈췄으면, 고를 자기 일이 살아 있어도 비운다.
#[tokio::test]
async fn a_stopped_work_found_above_blanks_the_card() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, note, piece) = x.cut_by_a_notice(&second).await;
    let found = x.stamped(&piece, &second, "team_delegated").await.unwrap();
    let card = x.stuck_merge(&head, &note).await;
    x.mark_stopped(&found).await;
    assert_eq!(x.allow_once(&card, &x.a, None).await, None);
    assert_eq!(x.left_empty(&card).await, "found_stopped");
}

/// 처음 시킨 스레드가 다른 채널에 있을 때 거기서 멈춘 기록도 본다.
#[tokio::test]
async fn a_stop_in_the_first_threads_own_channel_blanks_the_card() {
    let Some(x) = world().await else { return };
    x.resuming();
    let second = x.agent_named("aw-second").await;
    let far: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('aw-far', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    // 처음 시킨 스레드는 x.ch, 카드가 서는 스레드는 far 다.
    let start = x.say(&x.a, None, "@aw-second start").await;
    x.lease_of(&second, &start).await;
    let there = x.say_in(&x.a, &far, None, "here").await;
    let piece = x
        .call(&second, Some(&start), &far, &there, "aw-bot", "report")
        .await;
    let work = x.stamped(&piece, &x.bot, "team_delegated").await.unwrap();
    let l = x.lease(&piece).await;
    x.end(&l).await;
    for (stopped, want) in [(false, Some(work)), (true, None)] {
        let note = x
            .call(&second, Some(&start), &far, &there, "aw-bot", "none")
            .await;
        x.cut(&note, &x.bot).await;
        let l = x.lease(&note).await;
        let card = x.refused_card(&x.bot, &far, &there, &note, &l).await;
        x.end(&l).await;
        if stopped {
            // 이 스레드에서 돌지 않은 다른 에이전트의 턴이라 일의 담당으로는 걸리지 않는다.
            let third = agent(&x.pool, "aw-third", &x.a.0).await;
            x.person_stop_line(
                &third,
                json!({ "threadRootId": start, "channelId": x.ch }),
                "0 seconds",
            )
            .await;
        }
        assert_eq!(x.allow_once(&card, &x.a, None).await, want);
        let why = if stopped { "person_stopped" } else { "" };
        assert_eq!(x.left_empty(&card).await, why);
    }
}

/// 자동화가 끼었거나, 넘긴 쪽이 닫은 위임의 끝으로 깬 턴은 비운다. PR 감시는 건 턴이 하나로 정해질 때만 올라간다.
#[tokio::test]
async fn watches_and_ended_pieces_are_followed_only_when_known() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, _, piece) = x.cut_by_a_notice(&second).await;
    for (n, beside) in [(1, false), (2, true)] {
        let note = x.notice(&second, &piece, &head).await;
        let l = x.lease(&note).await;
        let extra = match beside {
            true => Some(x.lease(&x.notice(&second, &piece, &head).await).await),
            false => None,
        };
        let watch = x.watch(&x.bot, n, &head, Some(&l)).await;
        x.end(&l).await;
        if let Some(e) = &extra {
            x.end(e).await;
        }
        x.merged(&x.bot, &watch).await;
        let line: String = sqlx::query_scalar(
            "select message_id::text from wake where origin = 'pr_watch' order by created_at desc limit 1",
        )
        .fetch_one(&x.pool)
        .await
        .unwrap();
        let card = x.stuck_merge(&head, &line).await;
        let want = (!beside).then(|| root.clone());
        assert_eq!(x.allow_once(&card, &x.a, None).await, want, "{n}");
        let why = if beside { "watch_unknown" } else { "" };
        assert_eq!(x.left_empty(&card).await, why);
    }
    // 에이전트의 이름으로 나간 자동화 글에는 주인이 적혀 있다.
    for (owner, why) in [(&x.a.0, "automation"), (&x.b.0, "others")] {
        let note = x.notice(&second, &piece, &head).await;
        let card = x.stuck_merge(&head, &note).await;
        x.run(
            "update message set meta = coalesce(meta, '{}') \
                    || jsonb_build_object('automation', jsonb_build_object('ownerId', $2::text)) where id = $1::uuid",
            &[&note, &owner.id],
        )
        .await;
        assert_eq!(x.allow_once(&card, &x.a, None).await, None);
        assert_eq!(x.left_empty(&card).await, why);
    }
}

/// 넘긴 쪽이 결과 글 없이 닫은 위임의 소식으로 깬 빈 턴은 더 올라가지 않는다. 담당 자신의 보고로 끝난 것이면 그 위임을 건 턴으로 올라간다.
#[tokio::test]
async fn an_ended_piece_is_followed_only_by_the_delegates_own_post() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    for (by_delegate, why) in [(true, ""), (false, "call_stopped")] {
        let (head, root, _, piece) = x.cut_by_a_notice(&second).await;
        // 결말은 위임 글로 위임자를 깨운다.
        x.report(&second, &piece, &x.ch, &head).await;
        x.cut(&piece, &x.bot).await;
        let card = x.stuck_merge(&head, &piece).await;
        if !by_delegate {
            x.run(
                "update team_delegation_item set outcome = 'canceled' where delegation_id = $1::uuid",
                &[&x.delegation_of(&piece).await],
            )
            .await;
        }
        let want = by_delegate.then_some(root);
        assert_eq!(x.allow_once(&card, &x.a, None).await, want);
        assert_eq!(x.left_empty(&card).await, why);
    }
}

/// 거슬러 올라가는 길에 다른 소유자의 에이전트가 끼면 잇지 않는다 — 그 턴의 일이 비었든 실렸든 같다. 소유자가 같으면 잇는다.
#[tokio::test]
async fn a_path_through_another_owners_agent_stays_empty() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, _, piece) = x.cut_by_a_notice(&second).await;
    for (n, (owner, why)) in [(&x.a.0, ""), (&x.b.0, "path_owner")].iter().enumerate() {
        let third = agent(&x.pool, &format!("aw-mid{n}"), owner).await;
        for empty in [true, false] {
            let note = x
                .through(&second, &third, &piece, &head, &head, empty)
                .await;
            let card = x.stuck_merge(&head, &note).await;
            let want = why.is_empty().then(|| root.clone());
            assert_eq!(x.allow_once(&card, &x.a, None).await, want, "{n} {empty}");
            assert_eq!(x.left_empty(&card).await, *why);
        }
    }
}

/// 옆 스레드에서 돌던 중간 턴을 거기서 사람이 멈췄으면 잇지 않는다. 멈춤이 없거나 다른 스레드·앞선 때의 것이면 잇는다.
#[tokio::test]
async fn a_stop_of_a_turn_on_the_path_in_a_side_thread_blanks_the_card() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let (head, root, _, piece) = x.cut_by_a_notice(&second).await;
    for empty in [true, false] {
        for (place, stopped) in [
            ("none", false),
            ("other", false),
            ("side", true),
            ("nowhere", !empty),
        ] {
            let side = x.say(&x.a, None, "side").await;
            let note = x
                .through(&second, &third, &piece, &side, &head, empty)
                .await;
            let card = x.stuck_merge(&head, &note).await;
            match place {
                "other" => {
                    let other = x.say(&x.a, None, "other").await;
                    let at = json!({ "threadRootId": other, "channelId": x.ch });
                    x.person_stop_line(&third, at, "0 seconds").await;
                    let at = json!({ "threadRootId": side, "channelId": x.ch });
                    x.person_stop_line(&third, at, "1 hour").await;
                }
                "side" => {
                    let at = json!({ "threadRootId": side, "channelId": x.ch });
                    x.person_stop_line(&third, at, "0 seconds").await;
                }
                // 스레드가 안 적힌 줄은 어느 스레드에서나 센다. 감사 줄은 지울 수 없어 맨 마지막에만 둔다.
                "nowhere" if stopped => {
                    x.person_stop_line(&third, json!({ "channelId": x.ch }), "0 seconds")
                        .await;
                }
                _ => {}
            }
            let want = (!stopped).then(|| root.clone());
            assert_eq!(
                x.allow_once(&card, &x.a, None).await,
                want,
                "{place} {empty}"
            );
            let why = match place {
                "side" => "path_stopped",
                "nowhere" if stopped => "person_stopped",
                _ => "",
            };
            assert_eq!(x.left_empty(&card).await, why, "{place} {empty}");
        }
    }
}

/// 중간 턴이 다른 채널의 옆 스레드에서 돌았으면 채널만·스레드만 적힌 멈춤도 그 턴의 멈춤으로 센다. 다른 채널의 멈춤은 세지 않는다.
#[tokio::test]
async fn a_loosely_recorded_stop_in_another_channel_still_blanks_the_card() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let (head, root, _, piece) = x.cut_by_a_notice(&second).await;
    for empty in [true, false] {
        for place in ["channel", "thread", "elsewhere"] {
            let mut far = vec![];
            for n in 0..2 {
                let id: String = sqlx::query_scalar(
                    "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
                )
                .bind(format!("aw-{place}-{empty}-{n}"))
                .bind(&x.a.0.id)
                .fetch_one(&x.pool)
                .await
                .unwrap();
                far.push(id);
            }
            let side = x.say(&x.a, None, "side").await;
            let note = x
                .through(&second, &third, &piece, &side, &head, empty)
                .await;
            x.run(
                "update message set channel_id = $2::uuid where id = $1::uuid",
                &[&side, &far[0]],
            )
            .await;
            let card = x.stuck_merge(&head, &note).await;
            let at = match place {
                "channel" => json!({ "channelId": far[0] }),
                "thread" => json!({ "threadRootId": side }),
                _ => json!({ "channelId": far[1] }),
            };
            x.person_stop_line(&third, at, "0 seconds").await;
            let stopped = place != "elsewhere";
            let want = (!stopped).then(|| root.clone());
            assert_eq!(
                x.allow_once(&card, &x.a, None).await,
                want,
                "{place} {empty}"
            );
            let why = if stopped { "path_stopped" } else { "" };
            assert_eq!(x.left_empty(&card).await, why, "{place} {empty}");
        }
    }
}

/// 다른 스레드의 턴이 이 스레드로 건 감시 — 그때 이 스레드에도 턴이 돌고 있었으면 누가 걸었는지 모르므로 비운다. 하나뿐이었으면 그 턴으로
/// 올라가고, 다른 사람이 깨운 턴이면 거기서 멈춘다.
#[tokio::test]
async fn a_watch_armed_from_another_thread_is_not_taken_for_this_ones() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, _, _, piece) = x.cut_by_a_notice(&second).await;
    for (n, beside, why) in [(1, true, "watch_unknown"), (2, false, "human_post")] {
        let far = x.say(&x.b, None, "@aw-bot look").await;
        x.cut(&far, &x.bot).await;
        let there = x.lease(&far).await;
        let here = match beside {
            true => Some(x.lease(&x.notice(&second, &piece, &head).await).await),
            false => None,
        };
        let watch = x.watch(&x.bot, n, &head, Some(&there)).await;
        x.end(&there).await;
        if let Some(l) = &here {
            x.end(l).await;
        }
        x.merged(&x.bot, &watch).await;
        let line: String = sqlx::query_scalar(
            "select message_id::text from wake where origin = 'pr_watch' order by created_at desc limit 1",
        )
        .fetch_one(&x.pool)
        .await
        .unwrap();
        let card = x.stuck_merge(&head, &line).await;
        assert_eq!(x.allow_once(&card, &x.a, None).await, None, "{n}");
        assert_eq!(x.left_empty(&card).await, why);
    }
}

/// 같은 뿌리의 다른 갈래가 결과 글 없이 닫혔어도, 지나온 길과 두 일이 살아 있으면 잇는다.
#[tokio::test]
async fn another_branch_closed_without_a_post_does_not_blank_the_card() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let (head, root, note, piece) = x.cut_by_a_notice(&second).await;
    let side = x
        .call(&second, Some(&piece), &x.ch, &head, "aw-third", "report")
        .await;
    assert!(x.stamped(&side, &third, "team_delegated").await.is_some());
    x.run(
        "update team_delegation_item set outcome = 'closed', closed_reason = 'delegator_close', closed_at = now() where delegation_id = $1::uuid",
        &[&x.delegation_of(&side).await],
    )
    .await;
    let card = x.stuck_merge(&head, &note).await;
    assert_eq!(x.allow_once(&card, &x.a, None).await, Some(root));
}

/// 계획 단계 카드의 답으로 깬 담당이 잇는 일(`step_work`)을 보는 도우미. 카드는 bot 이 세우고 담당은 second 다.
struct Step {
    second: Account,
    /// 카드의 스레드 · bot 의 일 · 카드.
    head: String,
    root: String,
    card: String,
}

impl World {
    /// A 가 bot 에게 시키고 bot 이 단계 `s1`(담당 second)에 이은 카드를 세운다. bot 의 턴은 계속 돈다.
    async fn step_card(&self) -> Step {
        harkroom_server::core::step_work::enable();
        harkroom_server::core::step_work::enable_fill();
        harkroom_server::core::measure::enable(self.pool.clone());
        let second = self.agent_named("aw-second").await;
        let (head, root, _) = self.started(&self.a, None).await;
        let card = self.ask(&head, &head).await;
        self.link(&head, &[("s1", &second, &card)]).await;
        Step {
            second,
            head,
            root,
            card,
        }
    }

    async fn link(&self, head: &str, steps: &[(&str, &Account, &str)]) {
        let steps: Vec<Value> = steps
            .iter()
            .map(|(id, who, card)| {
                json!({ "id": id, "title": id, "state": "active", "assigneeId": who.id, "dependsOn": [],
                    "links": [{ "kind": "card", "messageId": card }] })
            })
            .collect();
        self.run("delete from thread_plan where root_id = $1::uuid", &[head])
            .await;
        self.run(
            "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
            &[
                head,
                &self.ch,
                &json!({ "goal": "g", "groups": [], "steps": steps }).to_string(),
            ],
        )
        .await;
    }

    /// `who` 가 단계 `step` 으로 `to` 에게 맡긴다 — 위임 글.
    async fn hand(
        &self,
        who: &Account,
        cause: &str,
        head: &str,
        to: &Account,
        step: &str,
        expect: &str,
    ) -> String {
        let args = json!({ "channelId": self.ch, "threadRootId": head, "body": "please", "to": [to.handle],
            "expect": expect, "planStepId": step });
        let out = answer_call(&self.st, who, &args, Some(cause), None, true, true)
            .await
            .expect("call not posted");
        self.last_post(who, head, &out).await
    }

    /// `actor` 가 카드에 답하고 담당이 깬다 — 그 깨움의 일.
    async fn step_wakes(&self, s: &Step, actor: &Account) -> Option<String> {
        self.answer(&s.card, &actor.id).await;
        self.step_wake(&s.card, &s.second, actor).await
    }

    async fn step_wake(&self, card: &str, who: &Account, actor: &Account) -> Option<String> {
        use harkroom_server::core::ask_sync::{AskWake, wake_asker};
        let mut c = self.pool.acquire().await.unwrap();
        wake_asker(
            &mut c,
            "test",
            Some(&who.id),
            &actor.id,
            card,
            AskWake::Step,
        )
        .await;
        self.stamped(card, who, "ask_answered").await
    }

    /// 카드의 답이 비운 까닭 — `way` 는 `answer`·`call`. 이었으면 빈 글자다.
    async fn step_why(&self, card: &str, way: &str) -> String {
        for _ in 0..100 {
            let got: Option<Option<String>> = sqlx::query_scalar(
                "select detail->>'why' from measure_event where kind = 'auth_work.step_answer' and ref_id = $1 \
                    and detail->>'way' = $2",
            )
            .bind(card)
            .bind(way)
            .fetch_optional(&self.pool)
            .await
            .unwrap();
            if let Some(why) = got {
                return why.unwrap_or_default();
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
        panic!("no {way} measurement for the card");
    }

    async fn lease_work_of(&self, lease: &str) -> Option<String> {
        sqlx::query_scalar("select auth_work_id::text from secret_turn_lease where id = $1::uuid")
            .bind(lease)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// 답 → 빈 담당 턴 → 같은 단계로 온 위임 → 머지 판정. 이미 도는 턴이 위임의 일을 얻고, 같은 원인으로 다시 받은 임대도 잇는다. 두 턴이 일 하나를
/// 가지므로 한쪽을 멈추면 다른 쪽의 판정도 닫힌다.
#[tokio::test]
async fn a_piece_handed_after_the_answer_reaches_the_running_step_turn() {
    let Some(x) = world().await else { return };
    let s = x.step_card().await;
    x.grant(&s.second).await;
    assert_eq!(x.step_wakes(&s, &x.a.0).await, None);
    assert_eq!(x.step_why(&s.card, "answer").await, "no_piece");
    let l = x.lease_of(&s.second, &s.card).await;
    assert_eq!(x.judged(&s.second, &l).await.0, Some("no_work"));

    let piece = x
        .hand(&x.bot, &s.head, &s.head, &s.second, "s1", "report")
        .await;
    let work = x.stamped(&piece, &s.second, "team_delegated").await;
    assert!(work.is_some() && work != Some(s.root.clone()));
    assert_eq!(x.lease_work_of(&l).await, work);
    assert_eq!(x.step_why(&s.card, "call").await, "");
    assert_eq!(x.judged(&s.second, &l).await.0, None);
    // 소식이 끊긴 임대를 같은 원인으로 다시 받는다.
    x.run(
        "update secret_turn_lease set created_at = now() - interval '2 hours', last_renewed_at = now() - interval '1 hour', \
            expires_at = now() - interval '1 minute' where id = $1::uuid",
        &[&l],
    )
    .await;
    let again = x.lease_of(&s.second, &s.card).await;
    assert_eq!(x.lease_work_of(&again).await, work);

    let beside = x.lease_of(&s.second, &piece).await;
    assert_eq!(x.judged(&s.second, &beside).await.0, None);
    assert_eq!(x.stop(&s.second, &s.head, &piece).await, None);
    assert_eq!(x.judged(&s.second, &again).await.0, Some("canceled"));
}

/// 아직 시작하지 않은 턴은 깨움에 적혀, 받는 임대가 잇는다.
#[tokio::test]
async fn a_step_turn_not_yet_started_takes_the_piece_from_its_wake() {
    let Some(x) = world().await else { return };
    let s = x.step_card().await;
    assert_eq!(x.step_wakes(&s, &x.a.0).await, None);
    let piece = x
        .hand(&x.bot, &s.head, &s.head, &s.second, "s1", "report")
        .await;
    let work = x.stamped(&piece, &s.second, "team_delegated").await;
    assert!(work.is_some());
    let l = x.lease_of(&s.second, &s.card).await;
    assert_eq!(x.lease_work_of(&l).await, work);
}

/// 답할 때 이미 그 단계로 맡긴 위임이 있으면 담당 자신의 일로 깬다 — 열려 있든 보고했든.
#[tokio::test]
async fn an_answer_returns_the_assignee_to_the_piece_it_already_has() {
    let Some(x) = world().await else { return };
    for reported in [false, true] {
        let s = x.step_card().await;
        let piece = x
            .hand(&x.bot, &s.head, &s.head, &s.second, "s1", "report")
            .await;
        let work = x.stamped(&piece, &s.second, "team_delegated").await;
        assert!(work.is_some());
        if reported {
            let l = x.lease_of(&s.second, &piece).await;
            x.report(&s.second, &piece, &x.ch, &s.head).await;
            x.end(&l).await;
        }
        assert_eq!(x.step_wakes(&s, &x.a.0).await, work, "{reported}");
    }
}

/// 멈춘 위임의 일은 잇지 않는다.
#[tokio::test]
async fn a_stopped_piece_is_not_returned_to_the_assignee() {
    let Some(x) = world().await else { return };
    for case in ["none", "assignee", "by_delegator", "lead"] {
        let s = x.step_card().await;
        let piece = x
            .hand(&x.bot, &s.head, &s.head, &s.second, "s1", "report")
            .await;
        let work = x.stamped(&piece, &s.second, "team_delegated").await;
        assert!(work.is_some());
        let mut at = json!({ "channelId": x.ch, "threadRootId": s.head });
        if case == "by_delegator" {
            at["via"] = json!("delegator");
        }
        let who = if case == "lead" { &x.bot } else { &s.second };
        if case != "none" {
            x.person_stop_line(who, at, "0 seconds").await;
        }
        x.answer(&s.card, &x.a.0.id).await;
        let card = x.ask(&s.head, &s.head).await;
        assert_ne!(card, s.card);
        x.link(&s.head, &[("s1", &s.second, &card)]).await;
        x.answer(&card, &x.a.0.id).await;
        let (want, why) = match case {
            "none" => (work, ""),
            _ => (None, "piece_stopped"),
        };
        let got = x.step_wake(&card, &s.second, &x.a.0).await;
        assert_eq!(got, want, "{case}");
        assert_eq!(x.step_why(&card, "answer").await, why, "{case}");
    }
}

/// 답할 때: 답한 사람이 다르거나, 카드에 일이 없거나, 다른 단계·`reply` 위임뿐이거나, 새 위임을 멈춘 뒤 옛 위임만 남았거나, 자동화가 끼었거나, 멈춘
/// 기록이 있으면 빈다.
#[tokio::test]
async fn an_answer_leaves_the_assignee_blank_when_anything_is_unclear() {
    let Some(x) = world().await else { return };
    for case in [
        "other_person",
        "no_card_work",
        "other_step",
        "reply",
        "later_stopped",
        "automation",
        "person_stopped",
        "delegator_stopped",
        "permission",
        "by_text",
        "mirror",
    ] {
        let s = x.step_card().await;
        let (step, expect) = match case {
            "other_step" => ("s2", "report"),
            "reply" => ("s1", "reply"),
            _ => ("s1", "report"),
        };
        x.link(
            &s.head,
            &[("s1", &s.second, &s.card), ("s2", &s.second, &s.head)],
        )
        .await;
        x.hand(&x.bot, &s.head, &s.head, &s.second, step, expect)
            .await;
        let mut actor = &x.a.0;
        let meta = async |patch: Value| {
            x.run(
                "update message set meta = meta || $2::jsonb where id = $1::uuid",
                &[&s.card, &patch.to_string()],
            )
            .await;
        };
        let stopped = json!({ "channelId": x.ch, "threadRootId": s.head });
        let mut want = case;
        match case {
            "other_person" => (actor, want) = (&x.b.0, "card_work"),
            "no_card_work" => {
                x.run(
                    "delete from auth_work_card where message_id = $1::uuid",
                    &[&s.card],
                )
                .await;
                want = "card_work";
            }
            "other_step" | "reply" => want = "no_piece",
            "later_stopped" => {
                // 둘째 위임을 다른 단계로 세우고 멈춘다 — 첫 위임은 열린 채 남는다.
                let next = x
                    .hand(&x.bot, &s.head, &s.head, &s.second, "s2", "report")
                    .await;
                x.run(
                    "update team_delegation_item set outcome = null, closed_at = null, closed_reason = null \
                      where delegation_id in (select d.id from team_delegation d join team_delegation n on n.thread_root_id = d.thread_root_id \
                               and n.id <> d.id where n.message_id = $1::uuid)",
                    &[&next],
                )
                .await;
                let w = x.stamped(&next, &s.second, "team_delegated").await.unwrap();
                x.run(
                    "update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid",
                    &[&w, &x.a.0.id],
                )
                .await;
            }
            "automation" => {
                x.run(
                    "update message set meta = coalesce(meta, '{}') || '{\"automation\": {}}' where id = $1::uuid",
                    &[&s.head],
                )
                .await;
            }
            "person_stopped" => x.person_stop_line(&x.bot, stopped, "0 seconds").await,
            "delegator_stopped" => {
                let mut d = stopped;
                d["via"] = json!("delegator");
                x.person_stop_line(&s.second, d, "0 seconds").await;
                want = "person_stopped";
            }
            "permission" => {
                meta(json!({ "permissionRequest": {} })).await;
                want = "card";
            }
            _ => want = "card",
        }
        x.answer_raw(&s.card, &actor.id, case).await;
        assert_eq!(x.step_wake(&s.card, &s.second, actor).await, None, "{case}");
        assert_eq!(x.step_why(&s.card, "answer").await, want, "{case}");
    }
}

impl World {
    /// 카드에 답을 모양대로 적는다 — `by_text` 는 글로 한 답, `mirror` 는 거울 카드다.
    async fn answer_raw(&self, card: &str, actor: &str, shape: &str) {
        self.run(
            "update message set meta = jsonb_set(meta, '{ask}', meta->'ask' || jsonb_build_object('answeredWith', 'a', \
                'answeredBy', $2::text, 'answeredAt', now()::text) \
                || case $3 when 'by_text' then '{\"answeredVia\": \"reply\"}'::jsonb \
                           when 'mirror' then jsonb_build_object('mirrorOf', $1::text) else '{}'::jsonb end) where id = $1::uuid",
            &[card, actor, shape],
        )
        .await;
    }
}

/// 답 뒤의 위임이 도는 턴을 채우지 않는 때 — 다른 단계·`reply`·다른 에이전트의 위임, 답과 위임 사이의 멈춤(처음 시킨 스레드가 다른 채널이어도),
/// 권한 카드, 맞는 턴이 둘, 섞인 출처, 끝난 임대, 잠긴 임대, 권한이 없을 때. 위임과 그 깨움은 언제나 그대로 선다.
#[tokio::test]
async fn a_later_piece_leaves_the_step_turn_blank_when_anything_is_unclear() {
    let Some(x) = world().await else { return };
    for case in [
        "other_step",
        "reply",
        "other_lead",
        "person_stopped",
        "delegator_stopped",
        "two_turns",
        "mixed",
        "ended",
        "locked",
        "permission",
        "other_owner",
    ] {
        let s = x.step_card().await;
        x.link(
            &s.head,
            &[("s1", &s.second, &s.card), ("s2", &s.second, &s.head)],
        )
        .await;
        x.step_wakes(&s, &x.a.0).await;
        let l = x.lease_of(&s.second, &s.card).await;
        let (step, expect) = match case {
            "other_step" => ("s2", "report"),
            "reply" => ("s1", "reply"),
            _ => ("s1", "report"),
        };
        let at = json!({ "channelId": x.ch, "threadRootId": s.head });
        let (mut lead, mut cause, mut why) = (x.bot.clone(), s.head.clone(), None);
        let mut hold = None;
        match case {
            "other_lead" => {
                lead = agent(&x.pool, "aw-third", &x.a.0).await;
                cause = x.say(&x.a, Some(&s.head), "@aw-third go").await;
                x.lease_of(&lead, &cause).await;
            }
            "person_stopped" => {
                x.person_stop_line(&s.second, at, "0 seconds").await;
                why = Some("person_stopped");
            }
            "delegator_stopped" => {
                let mut d = at;
                d["via"] = json!("delegator");
                x.person_stop_line(&s.second, d, "0 seconds").await;
                why = Some("person_stopped");
            }
            "two_turns" => {
                let more = x.ask(&s.head, &s.head).await;
                assert_ne!(more, s.card);
                x.link(
                    &s.head,
                    &[("s1", &s.second, &s.card), ("s1", &s.second, &more)],
                )
                .await;
                x.answer(&more, &x.a.0.id).await;
                x.step_wake(&more, &s.second, &x.a.0).await;
                x.lease_of(&s.second, &more).await;
                why = Some("many");
            }
            "mixed" => {
                x.run("update wake set origin = 'agent_call' where message_id = $1::uuid and account_id = $2::uuid", &[&s.card, &s.second.id]).await;
            }
            "ended" => x.end(&l).await,
            "locked" => {
                let mut t = x.pool.begin().await.unwrap();
                sqlx::query("select 1 from secret_turn_lease where id = $1::uuid for update")
                    .bind(&l)
                    .execute(&mut *t)
                    .await
                    .unwrap();
                hold = Some(t);
                why = Some("busy");
            }
            "permission" => {
                x.run(
                    "update message set meta = meta || '{\"permissionRequest\": {}}' where id = $1::uuid",
                    &[&s.card],
                )
                .await;
                why = Some("card");
            }
            "other_owner" => {
                x.run(
                    "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid",
                    &[&s.second.id, &x.b.0.id],
                )
                .await;
                why = Some("other_bundle");
            }
            _ => {}
        }
        let piece = x
            .hand(&lead, &cause, &s.head, &s.second, step, expect)
            .await;
        drop(hold);
        assert!(
            x.stamped(&piece, &s.second, "team_delegated")
                .await
                .is_some(),
            "{case}"
        );
        assert_eq!(x.lease_work_of(&l).await, None, "{case}");
        assert_eq!(
            x.stamped(&s.card, &s.second, "ask_answered").await,
            None,
            "{case}"
        );
        if let Some(w) = why {
            assert_eq!(x.step_why(&s.card, "call").await, w, "{case}");
        }
    }
}

/// 이미 적힌 일은 새 위임이 덮지 않는다. 채우는 권한이 없으면(켜지지 않으면) 도는 턴만 비고 위임의 일은 그대로 선다.
#[tokio::test]
async fn a_later_piece_never_replaces_a_work_and_needs_its_own_switch() {
    let Some(x) = world().await else { return };
    harkroom_server::core::step_work::enable();
    let second = x.agent_named("aw-second").await;
    let (head, _, _) = x.started(&x.a, None).await;
    let card = x.ask(&head, &head).await;
    x.link(&head, &[("s1", &second, &card)]).await;
    x.answer(&card, &x.a.0.id).await;
    assert_eq!(x.step_wake(&card, &second, &x.a.0).await, None);
    let l = x.lease_of(&second, &card).await;
    let piece = x.hand(&x.bot, &head, &head, &second, "s1", "report").await;
    let first = x.stamped(&piece, &second, "team_delegated").await;
    assert!(first.is_some());
    assert_eq!(x.lease_work_of(&l).await, None);

    harkroom_server::core::step_work::enable_fill();
    x.run(
        "update secret_turn_lease set auth_work_id = $2::uuid where id = $1::uuid",
        &[&l, first.as_ref().unwrap()],
    )
    .await;
    let next = x.hand(&x.bot, &head, &head, &second, "s1", "report").await;
    assert_ne!(x.stamped(&next, &second, "team_delegated").await, first);
    assert_eq!(x.lease_work_of(&l).await, first);
}

/// 처음 시킨 스레드가 다른 채널에 있으면 그 스레드의 멈춤도 본다 — 채널은 그 스레드의 것과 견준다.
#[tokio::test]
async fn a_stop_in_the_first_threads_channel_leaves_the_step_turn_blank() {
    let Some(x) = world().await else { return };
    for stopped in [false, true] {
        let s = x.step_card().await;
        // 뿌리 일을 다른 채널의 스레드에서 시킨 것으로 옮긴다.
        let other: String = sqlx::query_scalar(
            "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text",
        )
        .bind(format!("aw-far-{stopped}"))
        .bind(&x.a.0.id)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        let far: String = sqlx::query_scalar(
            "insert into message(channel_id, author_id, kind, body) values ($1::uuid, $2::uuid, 'user', 'far') returning id::text",
        )
        .bind(&other)
        .bind(&x.a.0.id)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        x.run(
            "update auth_work set thread_root_id = $2::uuid, channel_id = $3::uuid where id = $1::uuid",
            &[&s.root, &far, &other],
        )
        .await;
        x.step_wakes(&s, &x.a.0).await;
        let l = x.lease_of(&s.second, &s.card).await;
        if stopped {
            let d = json!({ "channelId": other, "threadRootId": far });
            x.person_stop_line(&x.bot, d, "0 seconds").await;
        }
        let piece = x
            .hand(&x.bot, &s.head, &s.head, &s.second, "s1", "report")
            .await;
        let work = x.stamped(&piece, &s.second, "team_delegated").await;
        assert!(work.is_some());
        let want = if stopped { None } else { work };
        assert_eq!(x.lease_work_of(&l).await, want, "{stopped}");
    }
}

/// 닫고 다시 맡긴 위임 — 사람이 다른 스레드에서 시킨 일을 bot 이 작업 스레드에서 `aw-second` 와 `aw-third` 에게 맡겼고, third 의 보고로 다시 깬
/// 턴이 second 의 위임을 닫는다.
struct Redo {
    /// 사람이 시킨 글(그 스레드의 머리)과 그 뿌리 일.
    task: String,
    root: String,
    /// 작업 스레드.
    head: String,
    /// second 의 첫 위임과 그 일.
    given: String,
    old: String,
    /// 다시 깬 턴의 원인 글과 임대.
    cause: String,
    lease: String,
}

impl World {
    async fn redo_start(&self, before_waking: &str) -> Redo {
        let second = self.agent_named("aw-second").await;
        let third = self.agent_named("aw-third").await;
        let (task, root, l) = self.started(&self.a, None).await;
        let head = self.head_by(&self.bot, &task).await;
        let m = self
            .call(
                &self.bot,
                Some(&task),
                &self.ch,
                &head,
                "aw-second",
                "report",
            )
            .await;
        let old = self.stamped(&m, &second, "team_delegated").await.unwrap();
        let cause = self
            .call(
                &self.bot,
                Some(&task),
                &self.ch,
                &head,
                "aw-third",
                "report",
            )
            .await;
        self.end(&l).await;
        match before_waking {
            "" => {}
            "wake handled" | "wake open" | "wake closed later" => {
                self.say(&self.a, None, "@aw-bot something else").await;
            }
            "delegate wake open" => {
                self.say(&self.a, None, "@aw-second something else").await;
            }
            "lead stopped" => self.person_stop_line(&self.bot, json!({}), "0").await,
            "delegate stopped" => self.person_stop_line(&second, json!({}), "0").await,
            other => panic!("{other}"),
        }
        if before_waking == "wake handled" {
            self.run(
                "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and origin = 'human_post'",
                &[&self.bot.id],
            )
            .await;
        }
        let l = self.lease_of(&third, &cause).await;
        self.report(&third, &cause, &self.ch, &head).await;
        self.end(&l).await;
        if before_waking == "wake closed later" {
            self.run(
                "update wake set state = 'done', closed_at = now() where account_id = $1::uuid and origin = 'human_post'",
                &[&self.bot.id],
            )
            .await;
        }
        let lease = self.lease(&cause).await;
        assert_eq!(self.turn(&cause).await, Some(root.clone()));
        Redo {
            given: self.delegation_of(&m).await,
            task,
            root,
            head,
            old,
            cause,
            lease,
        }
    }

    /// bot 이 원인 글 `cause` 의 턴에서 second 의 위임을 닫는다.
    async fn close_second(&self, head: &str, cause: Option<&str>) {
        let args = json!({ "threadRootId": head, "delegate": "aw-second" });
        let out = delegation_close(&self.pool, &self.bot, &args, cause)
            .await
            .unwrap();
        assert!(out.contains("closed\\\":1"), "{out}");
    }

    async fn call_second(&self, head: &str, cause: &str) -> String {
        self.call(
            &self.bot,
            Some(cause),
            &self.ch,
            head,
            "aw-second",
            "report",
        )
        .await
    }

    /// 사람이 미리 써 둔 글이 새 스레드로 나가 `to` 를 깨운다.
    async fn say_ahead(&self, who: &(Account, String), body: &str, to: &Account) {
        self.run(
            "insert into scheduled_message(channel_id, author_id, body, send_at) \
             values ($1::uuid, $2::uuid, $3, now() - interval '1 minute')",
            &[&self.ch, &who.0.id, body],
        )
        .await;
        assert_eq!(
            harkroom_server::loops::scheduled::sweep(&self.pool, &self.st)
                .await
                .unwrap(),
            1
        );
        self.woken_by(to, "scheduled_post").await;
    }

    async fn closed_lease(&self, delegation: &str) -> Option<String> {
        sqlx::query_scalar(
            "select closed_lease_id::text from team_delegation_item where delegation_id = $1::uuid",
        )
        .bind(delegation)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

/// 위임자의 턴이 닫고 곧바로 같은 담당에게 다시 맡겼으면 앞 일은 멈춘 것이 아니다 — 앞 위임을 다른 턴이 걸었어도, 다른 턴이 함께 돌아도 같다.
#[tokio::test]
async fn a_piece_closed_and_given_again_goes_on() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    agent(&x.pool, "aw-third", &x.a.0).await;
    for how in [
        "plain",
        "wake handled",
        "another turn beside",
        "lease given again",
        "woken before by the same post",
        "replaced later",
        "old step kept",
    ] {
        let r = x
            .redo_start(if how == "wake handled" { how } else { "" })
            .await;
        let mut beside = None;
        match how {
            "another turn beside" => {
                // 앞 위임보다 먼저 선 깨움의 턴이 아직 돈다.
                x.run(
                    "update secret_turn_lease set ended_at = null where cause_message_id = $1::uuid",
                    &[&r.task],
                )
                .await;
                beside = Some(r.task.clone());
            }
            "lease given again" => {
                x.end(&r.lease).await;
                x.run(
                    "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                            expires_at, auth_work_id, reissue_of) \
                     select 'again', agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, auth_work_id, id \
                       from secret_turn_lease where id = $1::uuid",
                    &[&r.lease],
                )
                .await;
            }
            "woken before by the same post" => {
                x.run(
                    "insert into wake (account_id, message_id, reason, state, origin, created_at, closed_at) \
                     select account_id, message_id, reason, 'done', origin, created_at - interval '1 hour', created_at - interval '59 minutes' \
                       from wake where account_id = $1::uuid and message_id = $2::uuid and reason = 'delegation_done'",
                    &[&x.bot.id, &r.cause],
                )
                .await;
                x.run(
                    "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                            created_at, expires_at, ended_at) \
                     select 'before', agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                            created_at - interval '1 hour', created_at, created_at - interval '59 minutes' \
                       from secret_turn_lease where id = $1::uuid",
                    &[&r.lease],
                )
                .await;
            }
            "old step kept" => {
                x.run(
                    "update team_delegation set plan_step_id = 's1' where id = $1::uuid",
                    &[&r.given],
                )
                .await;
            }
            _ => {}
        }
        x.close_second(&r.head, Some(&r.cause)).await;
        assert!(x.closed_lease(&r.given).await.is_some(), "{how}");
        assert_eq!(x.canceled(&r.old).await, Some(true), "{how}: 닫기만 함");
        let m = x.call_second(&r.head, &r.cause).await;
        let new = x.stamped(&m, &second, "team_delegated").await.unwrap();
        if how == "old step kept" {
            assert_eq!(x.canceled(&r.old).await, Some(true), "다른 단계");
            let d = x.delegation_of(&m).await;
            x.run(
                "update team_delegation set plan_step_id = 's1' where id = $1::uuid",
                &[&d],
            )
            .await;
        }
        if how == "replaced later" {
            x.end(&r.lease).await;
            x.run(
                "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                        expires_at, auth_work_id) \
                 select 'later', agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, auth_work_id \
                   from secret_turn_lease where id = $1::uuid",
                &[&r.lease],
            )
            .await;
            let again = x.call_second(&r.head, &r.cause).await;
            assert_eq!(x.closed_as(&m).await.as_deref(), Some("superseded"));
            assert_ne!(x.stamped(&again, &second, "team_delegated").await, None);
        }
        assert_eq!(x.canceled(&r.old).await, Some(false), "{how}");
        assert_eq!(x.canceled(&new).await, Some(false), "{how}");
        // 닫힌 위임으로 돌던 담당의 턴이 부르면 그 일이 이어진다.
        let l = x.lease_of(&second, &x.message_of(&r.given).await).await;
        assert_eq!(
            x.turn_of(&second, &x.message_of(&r.given).await).await,
            Some(r.old.clone()),
            "{how}"
        );
        x.end(&l).await;
        // 뒤의 일이나 부모 일이 멈추면 앞 일도 멈춘 것이다.
        x.mark_stopped(if how == "plain" { &r.root } else { &new })
            .await;
        assert_eq!(x.canceled(&r.old).await, Some(true), "{how}: 멈춤");
        if let Some(t) = beside {
            x.run(
                "update secret_turn_lease set ended_at = now() where cause_message_id = $1::uuid",
                &[&t],
            )
            .await;
        }
    }
}

impl World {
    async fn message_of(&self, delegation: &str) -> String {
        sqlx::query_scalar("select message_id::text from team_delegation where id = $1::uuid")
            .bind(delegation)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// 사람의 말로 깬 턴이 맡기고, 닫고, 다시 맡긴 것도 잇는다. 그 말보다 먼저 맡긴 위임이면 비운다.
#[tokio::test]
async fn a_turn_woken_by_a_person_carries_only_what_it_gave() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let (head, root, l, m, old) = x.handed().await;
    x.close_second(&head, Some(&head)).await;
    x.call_second(&head, &head).await;
    assert_eq!(x.canceled(&old).await, Some(false));
    x.end(&l).await;

    // 그 턴이 맡기기 전이라도 턴이 선 뒤에 다른 말이 왔거나, 턴을 깨운 길을 모르면 비운다.
    for how in ["called before giving", "unknown origin"] {
        let (head, _, l) = x.started(&x.a, None).await;
        if how == "called before giving" {
            let p = x.say(&x.a, None, "@aw-bot wait").await;
            x.run(
                "update wake set state = 'done', closed_at = now() where message_id = $1::uuid",
                &[&p],
            )
            .await;
        }
        let m = x.call_second(&head, &head).await;
        let old = x.stamped(&m, &second, "team_delegated").await.unwrap();
        x.close_second(&head, Some(&head)).await;
        x.call_second(&head, &head).await;
        if how == "unknown origin" {
            assert_eq!(x.canceled(&old).await, Some(false));
            x.run(
                "update wake set auth_work_id = null, origin = 'unrecorded' where message_id = $1::uuid and account_id = $2::uuid",
                &[&head, &x.bot.id],
            )
            .await;
        }
        assert_eq!(x.canceled(&old).await, Some(true), "{how}");
        x.end(&l).await;
    }

    let (head, _, l, m2, old) = x.handed().await;
    let card = x.ask(&head, &head).await;
    x.end(&l).await;
    x.answer(&card, &x.a.0.id).await;
    let l = x.lease(&card).await;
    assert!(x.turn(&card).await.is_some());
    x.close_second(&head, Some(&card)).await;
    let n = x.call_second(&head, &card).await;
    assert_ne!(x.stamped(&n, &second, "team_delegated").await, None);
    assert_eq!(x.canceled(&old).await, Some(true));
    x.end(&l).await;
    assert_ne!(m, m2);
    assert!(!root.is_empty());
}

/// 같은 턴·같은 일이 아니거나 하나로 정해지지 않거나 사람의 말이 있었으면 닫힌 일은 멈춘 것이다.
#[tokio::test]
async fn a_piece_closed_and_given_again_is_a_stop_when_unsure() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    for how in [
        "wake open",
        "wake closed later",
        "delegate wake open",
        "lead stopped",
        "delegate stopped",
        "closed without a cause",
        "closed by another turn",
        "given again by another turn",
        "given to another agent",
        "given in another thread",
        "given again twice",
        "closed twice",
        "two closed and one given",
        "closed outside the lease",
        "lease ended before",
        "lease expired before",
        "lease gone",
        "lease without a work",
        "lease of another agent",
        "no wake",
        "wake of an unknown origin",
        "another parent",
        "heir canceled",
        "heir timed out",
        "heir idle",
        "heir too old",
        "delegate off",
        "post",
        "post in the first thread",
        "post deleted",
        "old post edited",
        "old post edited again after",
        "button",
        "card answered",
        "card closed",
        "lead called elsewhere",
        "delegate called elsewhere",
        "lead called by a post written ahead",
        "delegate called by a post written ahead",
        "call canceled",
        "terminal opened",
        "stopped between",
    ] {
        let early = matches!(
            how,
            "wake open"
                | "wake closed later"
                | "delegate wake open"
                | "lead stopped"
                | "delegate stopped"
        );
        let r = x.redo_start(if early { how } else { "" }).await;
        let card = x.ask(&r.head, &r.cause).await;
        let mut turns = vec![];
        let mut closing = Some(r.cause.clone());
        match how {
            "closed without a cause" => closing = None,
            "closed by another turn" => {
                x.run(
                    "update secret_turn_lease set ended_at = null where cause_message_id = $1::uuid",
                    &[&r.task],
                )
                .await;
                closing = Some(r.task.clone());
            }
            _ => {}
        }
        if how == "two closed and one given" {
            // 같은 담당·단계에 열린 위임이 둘이고, 이 턴이 둘 다 닫는다.
            let other = x.call_second(&r.head, &r.cause).await;
            x.run(
                "update team_delegation_item set outcome = null, closed_reason = null, closed_at = null where delegation_id = $1::uuid",
                &[&r.given],
            )
            .await;
            let args =
                json!({ "threadRootId": r.head, "delegationId": x.delegation_of(&other).await });
            delegation_close(&x.pool, &x.bot, &args, Some(&r.cause))
                .await
                .unwrap();
        }
        x.close_second(&r.head, closing.as_deref()).await;
        assert_eq!(
            x.closed_lease(&r.given).await.is_none(),
            closing.is_none(),
            "{how}"
        );
        // 닫은 뒤, 다시 맡기기 전.
        match how {
            "post" => {
                x.say(&x.a, Some(&r.head), "hold on").await;
            }
            "post in the first thread" => {
                x.say(&x.a, Some(&r.task), "hold on").await;
                x.quiet(&r.task).await;
            }
            "post deleted" => {
                let p = x.say(&x.a, Some(&r.head), "hold on").await;
                x.quiet(&r.head).await;
                x.run(
                    "update message set deleted_at = now() where id = $1::uuid",
                    &[&p],
                )
                .await;
            }
            "old post edited" => {
                x.run(
                    "update message set edited_at = now() where id = $1::uuid",
                    &[&r.task],
                )
                .await;
            }
            "button" => {
                x.run(
                    "insert into message (channel_id, thread_root_id, author_id, body, kind, meta) \
                     select channel_id, id, $2::uuid, 'pressed', 'system', '{\"uiAction\":{}}' from message where id = $1::uuid",
                    &[&r.head, &x.a.0.id],
                )
                .await;
            }
            "card answered" | "card closed" => {
                let sql = match how {
                    "card answered" => {
                        "update message set meta = jsonb_set(meta, '{ask,answeredAt}', to_jsonb(now())) where id = $1::uuid"
                    }
                    _ => {
                        "update message set meta = jsonb_set(meta, '{ask,closedAt}', to_jsonb(now())) where id = $1::uuid"
                    }
                };
                x.run(sql, &[&card]).await;
            }
            "lead called elsewhere" => {
                x.say(&x.a, None, "@aw-bot stop that").await;
            }
            "delegate called elsewhere" => {
                x.say(&x.b, None, "@aw-second stop that").await;
            }
            "lead called by a post written ahead" => {
                x.say_ahead(&x.a, "@aw-bot stop that", &x.bot).await;
            }
            "delegate called by a post written ahead" => {
                x.say_ahead(&x.b, "@aw-second stop that", &second).await;
            }
            "call canceled" => {
                let p = x.say(&x.a, None, "@aw-bot stop that").await;
                x.run(
                    "update wake set state = 'canceled', closed_at = now() where message_id = $1::uuid",
                    &[&p],
                )
                .await;
            }
            "terminal opened" => {
                x.run(
                    "insert into audit_log (action, target) values ('agent.interactive.opened', $1)",
                    &[&x.bot.id],
                )
                .await;
            }
            "stopped between" => {
                x.person_stop_line(&second, json!({ "via": "delegator" }), "0")
                    .await
            }
            _ => {}
        }
        // 다시 맡기기.
        let mut to = &second;
        let m = match how {
            "given again by another turn" => {
                x.run(
                    "update secret_turn_lease set ended_at = null where cause_message_id = $1::uuid",
                    &[&r.task],
                )
                .await;
                x.call_second(&r.head, &r.task).await
            }
            "given to another agent" => {
                to = &third;
                x.call(&x.bot, Some(&r.cause), &x.ch, &r.head, "aw-third", "report")
                    .await
            }
            "given in another thread" => {
                let other = x.head_by(&x.bot, &r.cause).await;
                x.call_second(&other, &r.cause).await
            }
            _ => x.call_second(&r.head, &r.cause).await,
        };
        let d = x.delegation_of(&m).await;
        let new = x.stamped(&m, to, "team_delegated").await.unwrap();
        match how {
            "given again twice" => {
                x.call_second(&r.head, &r.cause).await;
            }
            "closed twice" => {
                x.close_second(&r.head, Some(&r.cause)).await;
                turns.push(x.call_second(&r.head, &r.cause).await);
            }
            "closed outside the lease" => {
                x.run(
                    "update team_delegation_item set closed_at = (select created_at - interval '1 second' from secret_turn_lease \
                        where id = $1::uuid) where delegation_id = $2::uuid",
                    &[&r.lease, &r.given],
                )
                .await;
            }
            "lease ended before" => {
                x.run(
                    "update secret_turn_lease set ended_at = (select closed_at from team_delegation_item where delegation_id = $2::uuid) \
                      where id = $1::uuid",
                    &[&r.lease, &r.given],
                )
                .await;
            }
            "lease expired before" => {
                x.run(
                    "update secret_turn_lease set expires_at = (select closed_at from team_delegation_item where delegation_id = $2::uuid) \
                      where id = $1::uuid",
                    &[&r.lease, &r.given],
                )
                .await;
            }
            "lease gone" => {
                x.run(
                    "delete from secret_turn_lease where id = $1::uuid",
                    &[&r.lease],
                )
                .await;
            }
            "lease without a work" => {
                x.run(
                    "update secret_turn_lease set auth_work_id = null where id = $1::uuid",
                    &[&r.lease],
                )
                .await;
            }
            "lease of another agent" => {
                x.run(
                    "update secret_turn_lease set agent_id = $2::uuid where id = $1::uuid",
                    &[&r.lease, &second.id],
                )
                .await;
            }
            "no wake" => {
                x.run(
                    "delete from wake where message_id = $1::uuid and account_id = $2::uuid",
                    &[&r.cause, &x.bot.id],
                )
                .await;
            }
            "wake of an unknown origin" => {
                x.run(
                    "update wake set auth_work_id = null, origin = 'unrecorded' where message_id = $1::uuid and account_id = $2::uuid",
                    &[&r.cause, &x.bot.id],
                )
                .await;
            }
            "another parent" => {
                let (_, other, l) = x.started(&x.a, None).await;
                x.end(&l).await;
                x.run(
                    "update auth_work set parent_id = $2::uuid, root_id = $2::uuid where id = $1::uuid",
                    &[&new, &other],
                )
                .await;
            }
            "heir canceled" => x.outcome(&d, "canceled", None).await,
            "heir timed out" => x.outcome(&d, "timeout", None).await,
            "heir idle" => x.outcome(&d, "closed", Some("idle")).await,
            "heir too old" => x.outcome(&d, "closed", Some("max_age")).await,
            "delegate off" => {
                x.run(
                    "update account set disabled_at = now() where id = $1::uuid",
                    &[&second.id],
                )
                .await;
            }
            // 그 사이에 고치고 뒤에 또 고친 글은 마지막 때만 남는다.
            "old post edited again after" => {
                x.run(
                    "update message set edited_at = now() where id = $1::uuid",
                    &[&r.task],
                )
                .await;
            }
            _ => {}
        }
        assert_eq!(x.canceled(&r.old).await, Some(true), "{how}");
        x.end(&r.lease).await;
        x.run(
            "update secret_turn_lease set ended_at = now() where cause_message_id = $1::uuid and ended_at is null",
            &[&r.task],
        )
        .await;
        x.run(
            "update account set disabled_at = null, last_off_at = null where id = $1::uuid",
            &[&second.id],
        )
        .await;
        drop(turns);
    }
}

impl World {
    /// 그 스레드의 사람 글이 낸 깨움을 지운다 — 아무도 깨우지 않은 글로 만든다.
    async fn quiet(&self, root: &str) {
        self.run(
            "delete from wake w using message m where m.id = w.message_id and m.thread_root_id = $1::uuid \
                and w.origin in ('human_post', 'human_reply')",
            &[root],
        )
        .await;
    }
}

/// 닫은 턴을 적지 못해도 닫기는 되고, 이을 일을 읽지 못해도 그 일만 멈춘 것으로 남는다.
#[tokio::test]
async fn an_unreadable_closing_turn_changes_nothing_else() {
    let Some(x) = world().await else { return };
    let third = agent(&x.pool, "aw-third", &x.a.0).await;
    let r = x.redo_start("").await;
    x.run(
        "create function aw_refuse() returns trigger language plpgsql as $$ begin raise exception 'no'; end $$",
        &[],
    )
    .await;
    x.run(
        "create trigger aw_refuse before update of closed_lease_id on team_delegation_item for each row execute function aw_refuse()",
        &[],
    )
    .await;
    x.close_second(&r.head, Some(&r.cause)).await;
    assert_eq!(x.closed_lease(&r.given).await, None);
    x.run("drop trigger aw_refuse on team_delegation_item", &[])
        .await;
    x.end(&r.lease).await;

    let r = x.redo_start("").await;
    x.close_second(&r.head, Some(&r.cause)).await;
    x.call_second(&r.head, &r.cause).await;
    assert_eq!(x.canceled(&r.old).await, Some(false));
    let role = format!("aw_reader_{}", std::process::id());
    let mut c = x.pool.acquire().await.unwrap();
    for sql in [
        format!("create role {role}"),
        format!("grant select on all tables in schema public to {role}"),
        format!("revoke select on wake from {role}"),
        format!("set role {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *c)
            .await
            .unwrap();
    }
    let old = wake_origin::canceled(&mut c, &r.old).await;
    let root = wake_origin::canceled(&mut c, &r.root).await;
    for sql in [
        "reset role".to_owned(),
        format!("drop owned by {role}"),
        format!("drop role {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .execute(&mut *c)
            .await
            .unwrap();
    }
    assert_eq!(old, Some(true));
    assert_eq!(root, Some(false));
    assert!(!third.id.is_empty());
}

/// 같은 요청은 카드 한 장 — 도우미.
impl World {
    /// `cause` 로 도는 `bot` 의 턴이 `root` 스레드에서 청한다. 답은 도구 결과의 JSON.
    async fn asks_for(&self, cause: &str, root: &str, kind: &str, what: &str) -> Value {
        let mut args =
            json!({ "channelId": self.ch, "threadRootId": root, "kind": kind, "reason": "r" });
        args[if kind == "command" { "command" } else { "rule" }] = json!(what);
        use harkroom_server::core::permission_command::{Digest, Header};
        let files = match kind {
            "command" => Header::Digests(vec![Digest {
                path: "/tmp/k".into(),
                sha256: "0".repeat(64),
                size: 1,
                preview: None,
            }]),
            _ => Header::Absent,
        };
        let out = harkroom_server::core::mcp::permission_request::accept(
            &self.pool,
            Some(&self.st),
            &self.bot,
            &args,
            (Some(cause), None, Some(&self.operator)),
            &files,
            None,
        )
        .await
        .expect("no answer");
        let v: Value = serde_json::from_str(&out).unwrap();
        let v = v.get("result").cloned().unwrap_or(v);
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// 사람이 카드(또는 거울)에서 고른다.
    async fn picks(&self, base: &str, who: &(Account, String), card: &str, option: &str) {
        let h = [
            ("authorization", who.1.as_str()),
            ("content-type", "application/json"),
        ];
        let (s, _, b) = common::send(
            base,
            axum::http::Method::POST,
            &format!("/channels/{}/messages/{card}/ask-answer", self.ch),
            &h,
            &json!({ "optionId": option }).to_string(),
        )
        .await;
        assert!(s.is_success(), "{s} {b}");
    }

    /// `bot` 이 그 글로 깬 까닭들.
    async fn woke(&self, msg: &str) -> Vec<String> {
        sqlx::query_scalar(
            "select reason from wake where account_id = $1::uuid and message_id = $2::uuid and state <> 'canceled' order by 1",
        )
        .bind(&self.bot.id)
        .bind(msg)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn body(&self, msg: &str) -> String {
        sqlx::query_scalar("select body from message where id = $1::uuid")
            .bind(msg)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn requests(&self) -> i64 {
        self.count("select count(*) from permission_request where status = 'pending'")
            .await
    }

    /// A 가 연 스레드 셋에서 같은 도구 규칙을 청한다 — (카드, 거울 둘). 도는 턴은 모두 끝났다.
    async fn one_card_three_threads(&self) -> (String, [String; 2]) {
        let (head, _, l) = self.started(&self.a, None).await;
        let first = self.asks_for(&head, &head, "tool", RULE).await;
        self.end(&l).await;
        let card = first["cardMessageId"].as_str().unwrap().to_owned();
        let mut mirrors = Vec::new();
        for _ in 0..2 {
            let (head, _, l) = self.started(&self.a, None).await;
            let out = self.asks_for(&head, &head, "tool", RULE).await;
            assert_eq!(out["cardMessageId"], json!(card), "{out}");
            assert_eq!(out["requestId"], first["requestId"]);
            // 같은 스레드에서 다시 보내도 줄이 늘지 않는다.
            let again = self.asks_for(&head, &head, "tool", RULE).await;
            assert_eq!(again["mirrorMessageId"], out["mirrorMessageId"], "{again}");
            self.end(&l).await;
            mirrors.push(out["mirrorMessageId"].as_str().unwrap().to_owned());
        }
        assert_eq!(self.requests().await, 1);
        (card, mirrors.try_into().unwrap())
    }
}

/// 세 스레드의 같은 요청은 카드 한 장이고, 답·거절·만료가 세 스레드의 턴을 모두 깨운다. 어느 줄에서 눌러도 같다.
#[tokio::test]
async fn one_card_answers_every_thread_that_asked_the_same() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    x.keyed("on").await;
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let base = x.ask_base().await;

    // 허락 — 원래 카드에서, 그다음에는 거울에서 누른다. 깬 턴마다 그 규칙이 실린다.
    for from_mirror in [false, true] {
        let (card, mirrors) = x.one_card_three_threads().await;
        let meta = x.meta(&mirrors[0]).await;
        assert_eq!(meta["ask"]["mirrorOf"], json!(card));
        assert_eq!(meta["permissionMirror"]["sameRequest"], true);
        assert!(meta.get("permissionRequest").is_none());
        let also = x.meta(&card).await["permissionRequest"]["alsoThreads"].clone();
        assert_eq!(also.as_array().unwrap().len(), 2, "{also}");
        let line = x.body(&mirrors[0]).await;
        assert!(line.contains("기다린다") && line.contains(&card), "{line}");
        let at = if from_mirror { &mirrors[1] } else { &card };
        x.picks(&base, &x.a, at, "approve_mandate").await;
        for m in [&card, &mirrors[0], &mirrors[1]] {
            assert_eq!(x.woke(m).await, ["ask_answered"], "{m} of {card}");
            assert_eq!(x.meta(m).await["ask"]["answeredWith"], "approve_mandate");
            let l = x.lease(m).await;
            assert_eq!(x.rules(&x.bot, m).await, [RULE], "{m} of {card}");
            x.end(&l).await;
        }
        assert!(x.body(&mirrors[0]).await.starts_with("✓ 허락됨"));
        x.run("delete from account_grant", &[]).await;
        x.run("delete from mandate_line", &[]).await;
    }

    // 거절.
    let (card, mirrors) = x.one_card_three_threads().await;
    x.picks(&base, &x.a, &card, "deny").await;
    for m in [&card, &mirrors[0], &mirrors[1]] {
        assert_eq!(x.woke(m).await, ["ask_answered"], "{m}");
        assert_eq!(x.meta(m).await["ask"]["answeredWith"], "deny");
    }
    assert!(x.body(&mirrors[1]).await.starts_with("✗ 거절됨"));

    // 「이번 턴만」은 카드를 세운 스레드에만 통한다 — 다른 스레드의 턴은 규칙 없이 깨고, 다시 청하면 제 카드가 선다.
    let (card, mirrors) = x.one_card_three_threads().await;
    x.picks(&base, &x.a, &card, "approve_turn").await;
    let l = x.lease(&card).await;
    assert_eq!(x.rules(&x.bot, &card).await, [RULE]);
    x.end(&l).await;
    assert_eq!(x.woke(&mirrors[0]).await, ["ask_answered"]);
    assert!(
        x.body(&mirrors[0])
            .await
            .starts_with("다른 스레드에만 허락됨")
    );
    let l = x.lease(&mirrors[0]).await;
    assert!(x.rules(&x.bot, &mirrors[0]).await.is_empty());
    let root: String =
        sqlx::query_scalar("select thread_root_id::text from message where id = $1::uuid")
            .bind(&mirrors[0])
            .fetch_one(&x.pool)
            .await
            .unwrap();
    let out = x.asks_for(&mirrors[0], &root, "tool", RULE).await;
    assert!(out.get("mirrorMessageId").is_none(), "{out}");
    assert_eq!(x.requests().await, 1);
    x.end(&l).await;
    x.run(
        "update permission_request set status = 'denied' where status = 'pending'",
        &[],
    )
    .await;

    // 만료.
    let (card, mirrors) = x.one_card_three_threads().await;
    x.run(
        "update permission_request set expires_at = now() - interval '1 minute' where status = 'pending'",
        &[],
    )
    .await;
    let gone = harkroom_server::loops::permission_expire::expire_permission_requests(&x.pool, None)
        .await
        .unwrap();
    assert_eq!(gone.len(), 1);
    for m in [&card, &mirrors[0], &mirrors[1]] {
        assert_eq!(x.woke(m).await, ["ask_closed"], "{m}");
        assert_eq!(x.meta(m).await["ask"]["closedReason"], "expired");
    }
    assert!(x.body(&mirrors[0]).await.starts_with("시간이 지나 닫힘"));
}

/// 허락이 닿는 곳이 다른 요청은 한 장이 되지 않는다 — 다른 규칙, 다른 사람이 시킨 일, 다른 채널, 스레드에 묶이는 명령, 「이번 턴만」인 턴.
#[tokio::test]
async fn requests_that_reach_elsewhere_keep_their_own_card() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    x.keyed("on").await;
    harkroom_server::core::tool_work_judge::enable(x.pool.clone());
    let own = |v: &Value| {
        assert!(v.get("mirrorMessageId").is_none(), "{v}");
        v["cardMessageId"].as_str().expect("no card").to_owned()
    };
    let (head, _, l) = x.started(&x.a, None).await;
    let mut cards = vec![own(&x.asks_for(&head, &head, "tool", RULE).await)];
    let cmd = "kubectl --kubeconfig /tmp/k --context c get pods";
    cards.push(own(&x.asks_for(&head, &head, "command", cmd).await));
    x.end(&l).await;

    let (head, _, l) = x.started(&x.a, None).await;
    cards.push(own(&x
        .asks_for(&head, &head, "tool", "Bash(git log:*)")
        .await));
    cards.push(own(&x.asks_for(&head, &head, "command", cmd).await));
    x.end(&l).await;

    let (head, _, l) = x.started(&x.b, None).await;
    cards.push(own(&x.asks_for(&head, &head, "tool", RULE).await));
    x.end(&l).await;

    // 사람에게서 이어지지 않은 턴 — [이번 턴만] 카드는 남의 카드에 기대지 않고, 남도 그 카드에 기대지 않는다.
    let post = x.automation_post("aw-bot").await;
    let l = x.lease(&post).await;
    let out = x.asks_for(&post, &post, "tool", RULE).await;
    x.end(&l).await;
    if out.get("cardMessageId").is_some() {
        cards.push(own(&out));
    }

    let mut uniq = cards.clone();
    uniq.sort();
    uniq.dedup();
    assert_eq!(uniq.len(), cards.len());
    assert_eq!(x.requests().await, cards.len() as i64);

    // 다른 채널.
    let other: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('aw-other', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&x.a.0.id)
    .fetch_one(&x.pool)
    .await
    .unwrap();
    x.run(
        "update permission_request set channel_id = $1::uuid where card_message_id = $2::uuid",
        &[&other, &cards[0]],
    )
    .await;
    let (head, _, l) = x.started(&x.a, None).await;
    own(&x.asks_for(&head, &head, "tool", RULE).await);
    x.end(&l).await;
}

/// 여러 스레드가 나란히 청해도 카드는 한 장이고, 답이 거울과 겹쳐도 깨지 않는 스레드가 없다.
#[tokio::test]
async fn racing_requests_and_answers_lose_no_thread() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    x.keyed("on").await;
    let base = x.ask_base().await;
    for round in 0..6 {
        let mut heads = Vec::new();
        let mut leases = Vec::new();
        for _ in 0..3 {
            let (h, _, l) = x.started(&x.a, None).await;
            heads.push(h);
            leases.push(l);
        }
        let rule = format!("Bash(git show r{round}:*)");
        let (a, b) = tokio::join!(
            x.asks_for(&heads[0], &heads[0], "tool", &rule),
            x.asks_for(&heads[1], &heads[1], "tool", &rule),
        );
        assert_eq!(a["cardMessageId"], b["cardMessageId"], "{a} {b}");
        assert_eq!(x.requests().await, 1);
        let card = a["cardMessageId"].as_str().unwrap().to_owned();
        // 셋째 스레드가 청하는 사이에 답이 온다.
        let (c, ()) = tokio::join!(
            x.asks_for(&heads[2], &heads[2], "tool", &rule),
            x.picks(&base, &x.a, &card, "deny"),
        );
        let mut told = vec![card.clone()];
        for v in [&a, &b, &c] {
            if let Some(m) = v["mirrorMessageId"].as_str() {
                told.push(m.to_owned());
            }
        }
        assert!(told.len() >= 2);
        for m in &told {
            assert_eq!(x.woke(m).await, ["ask_answered"], "round {round} {m} {c}");
        }
        if c.get("mirrorMessageId").is_none() {
            assert_eq!(x.requests().await, 1, "늦게 온 요청은 제 카드가 선다: {c}");
            x.run(
                "update permission_request set status = 'denied' where status = 'pending'",
                &[],
            )
            .await;
        }
        for l in &leases {
            x.end(l).await;
        }
    }
}

/// 카드를 답 없이 닫는 순간에 온 같은 요청은 닫힌 카드를 기다리지 않고 제 카드를 세운다.
#[tokio::test]
async fn a_request_that_meets_a_closing_card_gets_its_own() {
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    x.keyed("on").await;
    for how in [
        "update message set meta = jsonb_set(meta, '{ask,closedAt}', to_jsonb(now())) where id = $1::uuid",
        "update message set deleted_at = now() where id = $1::uuid",
    ] {
        let (head, _, l) = x.started(&x.a, None).await;
        let first = x.asks_for(&head, &head, "tool", RULE).await;
        x.end(&l).await;
        let card = first["cardMessageId"].as_str().unwrap().to_owned();
        let (head, _, l) = x.started(&x.a, None).await;
        // 닫기를 커밋하지 않은 채 붙잡아, 청하는 쪽이 열린 카드를 읽고 난 뒤에 닫히게 한다.
        let mut tx = x.pool.begin().await.unwrap();
        sqlx::query(how)
            .bind(&card)
            .execute(&mut *tx)
            .await
            .unwrap();
        let (out, ()) = tokio::join!(x.asks_for(&head, &head, "tool", RULE), async {
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            tx.commit().await.unwrap();
        });
        x.end(&l).await;
        assert!(out.get("mirrorMessageId").is_none(), "{out}");
        assert_ne!(out["cardMessageId"], json!(card), "{out}");
        let left: i64 = sqlx::query_scalar(
            "select count(*) from message where meta->'ask'->>'mirrorOf' = $1 and deleted_at is null",
        )
        .bind(&card)
        .fetch_one(&x.pool)
        .await
        .unwrap();
        assert_eq!(left, 0);
        x.run(
            "update permission_request set status = 'denied' where status = 'pending'",
            &[],
        )
        .await;
    }
}

/// 카드 글을 지우면 다른 스레드의 줄도 닫히고 그 스레드의 턴이 깬다 — 시한을 기다리지 않고, 두 번 깨우지 않는다.
#[tokio::test]
async fn deleting_the_card_wakes_the_threads_that_wait_on_it() {
    use harkroom_server::loops::permission_expire::{
        close_lines_of_deleted_cards, expire_permission_requests,
    };
    let Some(x) = world().await else { return };
    harkroom_server::core::principal_shadow::enable();
    x.switch_on().await;
    x.keyed("on").await;
    let (card, mirrors) = x.one_card_three_threads().await;
    assert_eq!(close_lines_of_deleted_cards(&x.pool).await.unwrap(), 0);
    x.run(
        "update message set deleted_at = now() where id = $1::uuid",
        &[&card],
    )
    .await;
    assert_eq!(close_lines_of_deleted_cards(&x.pool).await.unwrap(), 1);
    assert_eq!(close_lines_of_deleted_cards(&x.pool).await.unwrap(), 0);
    x.run(
        "update permission_request set expires_at = now() - interval '1 minute' where status = 'pending'",
        &[],
    )
    .await;
    expire_permission_requests(&x.pool, None).await.unwrap();
    for m in &mirrors {
        assert_eq!(x.woke(m).await, ["ask_closed"], "{m}");
        assert!(x.meta(m).await["ask"]["closedAt"].is_string());
        assert!(x.body(m).await.starts_with("카드가 닫힘"));
    }

    // 루프보다 시한이 먼저 와도 같다.
    let (card, mirrors) = x.one_card_three_threads().await;
    x.run(
        "update message set deleted_at = now() where id = $1::uuid",
        &[&card],
    )
    .await;
    x.run(
        "update permission_request set expires_at = now() - interval '1 minute' where status = 'pending'",
        &[],
    )
    .await;
    expire_permission_requests(&x.pool, None).await.unwrap();
    for m in &mirrors {
        assert_eq!(x.woke(m).await, ["ask_closed"], "{m}");
    }
}

/// 이을 일이 없는 카드에 사람이 한 답(`core/card_root.rs`)을 보는 도우미.
impl World {
    /// A 가 부른 bot 이 일이 빈 턴에서 세운 카드 — (스레드, 카드). 턴은 끝났다.
    async fn bare_card(&self) -> (String, String) {
        let head = self.bare_head().await;
        let card = self.blank_card(&head, &head).await;
        (head, card)
    }

    /// A 가 부른 bot 의 일이 빈 스레드 — 카드는 아직 없다.
    async fn bare_head(&self) -> String {
        harkroom_server::core::card_root::enable();
        harkroom_server::core::measure::enable(self.pool.clone());
        let head = self.say(&self.a, None, "@aw-bot go").await;
        self.cut(&head, &self.bot).await;
        head
    }

    async fn blank_card(&self, head: &str, cause: &str) -> String {
        let l = self.lease(cause).await;
        let card = self.ask(head, cause).await;
        self.end(&l).await;
        let from = "select cause_message_id::text from message where id = $1::uuid";
        let from: Option<String> = sqlx::query_scalar(from)
            .bind(&card)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        assert_eq!(from.as_deref(), Some(cause), "a new card");
        card
    }

    /// 앱이 카드에 답하는 그 라우트 — `to` 는 카드나 묶음, `tail` 은 그 뒤 길.
    async fn press_card(&self, who: &str, to: &str, tail: &str, body: Value) {
        let base = self.ask_base().await;
        let (s, _, b) = common::send(
            &base,
            axum::http::Method::POST,
            &format!("/channels/{}/messages/{to}/{tail}", self.ch),
            &[("authorization", who), ("content-type", "application/json")],
            &body.to_string(),
        )
        .await;
        assert_eq!(s.as_u16(), 200, "{b}");
    }

    /// A 가 원본에서 첫 선택지를 누른다 — bot 이 깨어 이을 일.
    async fn picked(&self, card: &str) -> Option<String> {
        self.press_card(&self.a.1, card, "ask-answer", json!({ "optionId": "a" }))
            .await;
        self.stamped(card, &self.bot, "ask_answered").await
    }

    /// 카드의 답이 새 일을 세우지 않은 까닭. 세웠으면 빈 글자다.
    async fn no_root_why(&self, card: &str) -> String {
        for _ in 0..100 {
            let got: Option<Option<String>> = sqlx::query_scalar(
                "select detail->>'why' from measure_event where kind = 'auth_work.card_root' and ref_id = $1",
            )
            .bind(card)
            .fetch_optional(&self.pool)
            .await
            .unwrap();
            if let Some(why) = got {
                return why.unwrap_or_default();
            }
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        }
        panic!("no card root measurement");
    }

    /// second 가 쓴 글로 bot 이 깨어 일이 빈 턴에서 세운 카드 — (스레드, 부른 글, 카드).
    async fn called_card(&self, second: &Account) -> (String, String, String) {
        let head = self.bare_head().await;
        let call = self
            .call(second, None, &self.ch, &head, "aw-bot", "none")
            .await;
        self.cut(&call, &self.bot).await;
        let card = self.blank_card(&head, &call).await;
        (head, call, card)
    }
}

/// 소유자가 원본에서 누르면 새 뿌리 일이 서고, 그 턴이 세운 다음 카드의 답은 같은 일을 잇는다. 위임장은 생기지 않고, 명령 기록은 이 일과 그 하위
/// 일을 `card` 로 가른다.
#[tokio::test]
async fn an_owners_answer_to_a_card_without_work_opens_a_root() {
    use harkroom_server::core::command_look::{parse_body, place};
    let Some(x) = world().await else { return };
    let (head, card) = x.bare_card().await;
    let mandates = x.count("select count(*) from mandate").await;
    let work = x.picked(&card).await.expect("a new root");
    assert_eq!(x.no_root_why(&card).await, "");
    let (id, who, source, root) = x.work(&card, &x.bot.id).await.unwrap();
    assert_eq!(
        (&id, &who, &source, root),
        (&work, &x.a.0.id, &card, true),
        "{head}"
    );
    let row = x.child(&work).await;
    assert_eq!(row[4..], [Some(x.bot.id.clone()), Some(x.a.0.id.clone())]);
    assert_eq!(x.count("select count(*) from mandate").await, mandates);

    let l = x.lease(&card).await;
    assert_eq!(x.lease_work_of(&l).await, Some(work.clone()));
    let next = x.ask(&head, &card).await;
    let second = x.agent_named("aw-second").await;
    let piece = x
        .call(&x.bot, Some(&card), &x.ch, &head, "aw-second", "report")
        .await;
    assert!(
        x.stamped(&piece, &second, "team_delegated").await.is_some(),
        "a child under the new root"
    );
    let l2 = x.lease_of(&second, &piece).await;
    for (who, lease) in [(&x.bot, &l), (&second, &l2)] {
        x.run(
            "update secret_turn_lease set token_hash = $2 where id = $1::uuid",
            &[lease, &harkroom_server::auth::hash_token("aw-card-token")],
        )
        .await;
        let look = parse_body(Some(&json!({
            "leaseId": lease, "token": "aw-card-token", "answer": "clear", "why": null, "rules": [], "spared": false, "micros": 1,
        })));
        let at = place(&x.pool, &who.id, &x.operator, &look.unwrap()).await;
        assert_eq!(at.unwrap().unwrap().2.as_deref(), Some("card"));
    }
    assert_eq!(x.picked(&next).await, Some(work));
}

/// 직접 쓴 답도, 다른 에이전트의 일로 돌던 턴이 세운 카드도, 기록이 끊긴 카드도 세운다.
#[tokio::test]
async fn a_written_answer_and_a_broken_record_open_a_root_too() {
    let Some(x) = world().await else { return };
    let (_, card) = x.bare_card().await;
    let said = json!({ "text": "이렇게 해 줘" });
    x.press_card(&x.a.1, &card, "ask-answer", said).await;
    assert!(x.stamped(&card, &x.bot, "ask_answered").await.is_some());

    let second = x.agent_named("aw-second").await;
    let head = x.bare_head().await;
    let other = x.say(&x.a, Some(&head), "@aw-second go").await;
    let theirs = x.work(&other, &second.id).await.unwrap().0;
    let m = x.say(&x.a, Some(&head), "@aw-bot go").await;
    x.run(
        "update wake set auth_work_id = $3::uuid where message_id = $1::uuid and account_id = $2::uuid",
        &[&m, &x.bot.id, &theirs],
    )
    .await;
    let card = x.blank_card(&head, &m).await;
    let got = x.picked(&card).await;
    assert!(got.is_some() && got != Some(theirs), "{got:?}");

    let (_, card) = x.bare_card().await;
    x.run(
        "update message set cause_message_id = null where id = $1::uuid",
        &[&card],
    )
    .await;
    assert!(x.picked(&card).await.is_some());

    let (_, _, card) = x.called_card(&second).await;
    assert!(
        x.picked(&card).await.is_some(),
        "the caller's turn is unknown"
    );
}

/// 원본에서 로그인 세션으로 누른 답이 아니거나, 소유자가 아니거나, 고친 카드면 비운다.
#[tokio::test]
async fn an_answer_from_elsewhere_opens_nothing() {
    use harkroom_server::core::ask_sync::{AskWake, wake_asker};
    let Some(x) = world().await else { return };
    for (case, want) in [
        ("mirror", "place"),
        ("bundle", "place"),
        ("bulk", "place"),
        ("by_text", "place"),
        ("unmarked", "place"),
        ("not_owner", "not_owner"),
        ("owner_changed", "not_owner"),
        ("edited", "changed"),
        ("has_work", "has_work"),
    ] {
        let (head, mut card) = x.bare_card().await;
        let pick = json!({ "optionId": "a" });
        match case {
            "mirror" => {
                let other = x.say(&x.a, None, "elsewhere").await;
                let mirror: String = sqlx::query_scalar(
                    "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) \
                     select channel_id, author_id, $2::uuid, 'copy', 'user', jsonb_set(meta, '{ask,mirrorOf}', to_jsonb($1::text)) \
                       from message where id = $1::uuid returning id::text",
                )
                .bind(&card)
                .bind(&other)
                .fetch_one(&x.pool)
                .await
                .unwrap();
                x.press_card(&x.a.1, &mirror, "ask-answer", pick).await;
            }
            "bundle" | "bulk" => {
                x.run(
                    "update message set meta = jsonb_set(meta, '{ask,options,0,recommended}', 'true') where id = $1::uuid",
                    &[&card],
                )
                .await;
                let bundle: String = sqlx::query_scalar(
                    "insert into message(channel_id, author_id, thread_root_id, body, kind, meta) values ($1::uuid, $2::uuid, $3::uuid, 'b', 'user', \
                       jsonb_build_object('kind', 'askBundle', 'askBundle', jsonb_build_object('items', \
                         jsonb_build_array(jsonb_build_object('rootId', $4::text, 'options', '[]'::jsonb))))) returning id::text",
                )
                .bind(&x.ch)
                .bind(&x.bot.id)
                .bind(&head)
                .bind(&card)
                .fetch_one(&x.pool)
                .await
                .unwrap();
                let (tail, body) = match case {
                    "bundle" => (
                        "ask-bundle/answer",
                        json!({ "rootId": card, "optionId": "a" }),
                    ),
                    _ => ("ask-bundle/accept-recommended", json!({})),
                };
                x.press_card(&x.a.1, &bundle, tail, body).await;
            }
            "by_text" | "unmarked" => {
                x.answer_raw(&card, &x.a.0.id, case).await;
                let mut c = x.pool.acquire().await.unwrap();
                let (bot, by) = (x.bot.id.as_str(), x.a.0.id.as_str());
                wake_asker(&mut c, "test", Some(bot), by, &card, AskWake::Answered).await;
            }
            "not_owner" => x.press_card(&x.b.1, &card, "ask-answer", pick).await,
            "owner_changed" => {
                let own = "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid";
                x.run(own, &[&x.bot.id, &x.b.0.id]).await;
                x.press_card(&x.a.1, &card, "ask-answer", pick).await;
                x.run(own, &[&x.bot.id, &x.a.0.id]).await;
            }
            "edited" => {
                x.run(
                    "update message set edited_at = now() where id = $1::uuid",
                    &[&card],
                )
                .await;
                x.press_card(&x.a.1, &card, "ask-answer", pick).await;
            }
            _ => {
                let (head, _, l) = x.started(&x.b, None).await;
                card = x.ask(&head, &head).await;
                x.end(&l).await;
                x.press_card(&x.a.1, &card, "ask-answer", pick).await;
            }
        }
        let got = x.stamped(&card, &x.bot, "ask_answered").await;
        assert_eq!(got, None, "{case}");
        assert_eq!(x.no_root_why(&card).await, want, "{case}");
    }
}

/// 보통 선택 카드가 아니면 비운다.
#[tokio::test]
async fn a_special_card_opens_nothing() {
    use harkroom_server::core::ask_sync::{AskWake, wake_asker};
    let Some(x) = world().await else { return };
    for key in [
        "permissionRequest",
        "permissionMirror",
        "mergeDenial",
        "chainBackstop",
        "loopStall",
        "stuckCard",
        "deviceWaitCard",
    ] {
        let (_, card) = x.bare_card().await;
        x.run(
            "update message set meta = jsonb_set(jsonb_set(meta, '{ask}', meta->'ask' || jsonb_build_object('answeredWith', 'a', \
                'answeredBy', $2::text, 'answeredOn', 'original')), array[$3], '{}') where id = $1::uuid",
            &[&card, &x.a.0.id, key],
        )
        .await;
        let mut c = x.pool.acquire().await.unwrap();
        let (bot, by) = (x.bot.id.as_str(), x.a.0.id.as_str());
        wake_asker(&mut c, "test", Some(bot), by, &card, AskWake::Answered).await;
        let got = x.stamped(&card, &x.bot, "ask_answered").await;
        assert_eq!(got, None, "{key}");
        assert_eq!(x.no_root_why(&card).await, "kind", "{key}");
    }
}

/// 멈췄거나, 다른 사람이나 자동화가 끼었거나, 거슬러 올라가다 그런 것에 닿으면 비운다.
#[tokio::test]
async fn a_stop_or_someone_else_opens_nothing() {
    let Some(x) = world().await else { return };
    let second = x.agent_named("aw-second").await;
    let automation = "update message set meta = coalesce(meta, '{}') || '{\"automation\": {}}' where id = $1::uuid";
    for (case, want) in [
        ("stopped_by_person", "person_stopped"),
        ("stopped_by_delegator", "person_stopped"),
        ("stopped_neighbour", "person_stopped"),
        ("work_stopped", "work_stopped"),
        ("work_gone", "work_unknown"),
        ("others_here", "others"),
        ("automation_here", "automation"),
        ("others_above", "others"),
        ("others_work_above", "others"),
        ("automation_above", "automation"),
        ("cycle", "cycle"),
        ("too_far", "too_far"),
    ] {
        let head = x.bare_head().await;
        // 위의 턴이 부르는 꼴은 카드를 그 부름으로 돈 턴이 세운다.
        let above = case.ends_with("above") || ["cycle", "too_far"].contains(&case);
        let mut card = String::new();
        if !above {
            card = x.blank_card(&head, &head).await;
        }
        let at = json!({ "channelId": x.ch, "threadRootId": head });
        match case {
            "stopped_by_person" => x.person_stop_line(&x.bot, at, "0 seconds").await,
            "stopped_neighbour" => x.person_stop_line(&second, at, "0 seconds").await,
            "stopped_by_delegator" => {
                let mut at = at;
                at["via"] = json!("delegator");
                x.person_stop_line(&x.bot, at, "0 seconds").await;
            }
            "work_stopped" | "work_gone" => {
                let other = x.say(&x.a, Some(&head), "@aw-second go").await;
                let w = x.work(&other, &second.id).await.unwrap().0;
                x.run(
                    "update secret_turn_lease set auth_work_id = $2::uuid where cause_message_id = $1::uuid",
                    &[&head, &w],
                )
                .await;
                if case == "work_stopped" {
                    x.run(
                        "update auth_work set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = 'turn_stop' where id = $1::uuid",
                        &[&w, &x.a.0.id],
                    )
                    .await;
                } else {
                    x.run("delete from auth_work where id = $1::uuid", &[&w])
                        .await;
                }
            }
            "others_here" => {
                x.say(&x.b, Some(&head), "@aw-bot me too").await;
            }
            "automation_here" => {
                let m = x.say(&x.a, Some(&head), "round").await;
                x.run(automation, &[&m]).await;
            }
            _ => {
                // 다른 스레드에서 시작한 second 의 턴이 이 스레드의 bot 을 불렀다.
                let who = if case.starts_with("others") {
                    &x.b
                } else {
                    &x.a
                };
                let far = x.say(who, None, "@aw-second go").await;
                if case != "others_work_above" {
                    x.cut(&far, &second).await;
                }
                if case == "automation_above" {
                    x.run(automation, &[&far]).await;
                }
                let l = x.lease_of(&second, &far).await;
                let call = x
                    .call(&second, Some(&far), &x.ch, &head, "aw-bot", "none")
                    .await;
                x.end(&l).await;
                x.cut(&call, &x.bot).await;
                if ["cycle", "too_far"].contains(&case) {
                    // 있을 수 없는 사슬을 짓느라 원인 칸 지킴이를 끈다 — 시험마다 제 DB 다.
                    x.run(
                        "alter table message disable trigger message_cause_insert_only",
                        &[],
                    )
                    .await;
                }
                if case == "cycle" {
                    x.run(
                        "update message set cause_message_id = id where id = $1::uuid",
                        &[&call],
                    )
                    .await;
                }
                if case == "too_far" {
                    for _ in 0..70 {
                        x.run(
                            "with n as (insert into message(channel_id, author_id, body, kind, cause_message_id) \
                                 select channel_id, author_id, 'step', 'user', cause_message_id from message where id = $1::uuid returning id) \
                             update message m set cause_message_id = n.id from n where m.id = $1::uuid",
                            &[&call],
                        )
                        .await;
                    }
                }
                card = x.blank_card(&head, &call).await;
            }
        }
        assert_eq!(x.picked(&card).await, None, "{case}");
        assert_eq!(x.no_root_why(&card).await, want, "{case}");
    }
}

/// 읽지 못하면 비우고 답은 그대로 남는다. 카드가 세운 뿌리가 이미 있으면 또 세우지 않는다.
#[tokio::test]
async fn a_failed_read_or_a_second_root_opens_nothing() {
    let Some(x) = world().await else { return };
    let (_, card) = x.bare_card().await;
    x.run(
        "insert into auth_work (id, root_id, requester_account_id, source_message_id, channel_id, thread_root_id, assignee_account_id) \
         select n.id, n.id, $2::uuid, $1::uuid, $3::uuid, $1::uuid, $4::uuid from (select gen_random_uuid() as id) n",
        &[&card, &x.a.0.id, &x.ch, &x.bot.id],
    )
    .await;
    assert_eq!(x.picked(&card).await, None);
    assert_eq!(x.no_root_why(&card).await, "taken");

    let (_, card) = x.bare_card().await;
    x.run("alter table device_wait rename to device_wait_gone", &[])
        .await;
    assert_eq!(x.picked(&card).await, None);
    assert_eq!(x.no_root_why(&card).await, "unread");
}

/// 권한 카드는 카드에서 선 일을 「카드에 답함」으로 부르고, 에이전트가 쓴 카드의 글은 이름으로 쓰지 않는다.
#[tokio::test]
async fn a_permission_card_names_work_from_a_card_by_the_answer() {
    let Some(x) = world().await else { return };
    for (body, said) in [
        (json!({ "optionId": "a" }), "A"),
        (json!({ "text": "이렇게 해 줘" }), "이렇게 해 줘"),
    ] {
        let (head, card) = x.bare_card().await;
        x.press_card(&x.a.1, &card, "ask-answer", body).await;
        let (_, request) = x.stuck_merge(&head, &card).await;
        let v = x.seen_by(&x.bot, &request, &x.a.0.id).await;
        assert_eq!(v["answer"], said, "{v}");
        assert_eq!(v["name"], format!("카드에 답함: {said}"));
        assert_eq!(v["messageId"], card);
    }
    let (head, _, l) = x.started(&x.a, None).await;
    let (_, request) = x.refused_card(&x.bot, &x.ch, &head, &head, &l).await;
    let v = x.seen_by(&x.bot, &request, &x.a.0.id).await;
    assert_eq!((&v["answer"], &v["name"]), (&Value::Null, &json!("go")));
}
