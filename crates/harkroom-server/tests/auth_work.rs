//! 사람 글과 카드 답이 권한용 일(`auth_work`, 281)로 갈리는지를 **실제 길로** 본다: 사람 글은 `POST /channels/{id}/messages`, 카드는
//! MCP `message.ask`, 답은 카드 답 길. A 의 스레드에서 B 가 부른 턴, 인용·링크가 든 B 의 글, B 가 답한 A 의 카드는 A 의 일이 되지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::ask::answer_with_option;
use harkroom_server::core::mcp::message_ask::answer_plain;
use harkroom_server::core::mcp::msg_post::answer_call;
use harkroom_server::core::msg_post::{PostState, RestState, routes};
use harkroom_server::core::turn_lease::{Issue, issue};
use harkroom_server::core::wake_origin::{self, turn_work};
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

    async fn lease(&self, msg: &str) -> String {
        match issue(&self.pool, &self.bot.id, &self.operator, msg, None)
            .await
            .unwrap()
        {
            Issue::Ok(l) => l.lease_id,
            other => panic!("no lease: {other:?}"),
        }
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
