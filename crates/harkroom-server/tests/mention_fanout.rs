//! 호출함 쓰기(`core::mention_fanout::fan_out_calls`) — 부름 하나가 실제 스키마에 어떤 줄을 남기는지 본다: 사람은 inbox, 에이전트는 깨움
//! 행, 폰이 있는 사람은 푸시 줄, 숨긴 채널은 되살림. 차단·막힌 부름·겹친 부름·글쓴이 자신은 줄이 없어야 한다.
//! 사례마다 트랜잭션 안에서 글을 넣고 「누구를 부르나」 → 호출함 쓰기를 돌린 뒤 읽고 되돌린다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::mention_calls::{Input, Principal, resolve};
use harkroom_server::core::mention_fanout::{Post, fan_out_calls};
use harkroom_server::core::wake_origin::{Stamp, WakeOrigin};
use sqlx::{PgConnection, PgPool};
use std::collections::HashSet;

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

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, 'member', false) returning id::text",
        &[handle],
    )
    .await
}

async fn agent(pool: &PgPool, handle: &str, scope: &str, owner: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ($1, $1, 'agent', 'member', false) returning id::text",
        &[handle],
    )
    .await;
    exec(
        pool,
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, $2, $3::uuid)",
        &[&id, scope, owner],
    )
    .await;
    id
}

struct World {
    channel: String,
    h1: String,
    h2: String,
    h4: String,
    botc: String,
}

/// h3 는 이 채널을 숨겼고, h4 는 폰이 있고, h5 는 botc 를 막았다. botc 는 누구나, boto 는 소유자(h1)만 부른다.
async fn world(pool: &PgPool) -> World {
    let h1 = human(pool, "fo-h1").await;
    let h2 = human(pool, "fo-h2").await;
    let h3 = human(pool, "fo-h3").await;
    let h4 = human(pool, "fo-h4").await;
    let h5 = human(pool, "fo-h5").await;
    let botc = agent(pool, "fo-botc", "community", &h1).await;
    let boto = agent(pool, "fo-boto", "owner", &h1).await;
    let channel = one(
        pool,
        "insert into channel(name, kind, visibility) values ('fo-room', 'standard', 'public') returning id::text",
        &[],
    )
    .await;
    for (name, lead) in [("fo-squad", Some(&botc)), ("fo-crowd", None)] {
        let id = one(
            pool,
            "insert into agent_team(name, created_by, invoke_scope, owner_account_id) \
             values ($1, $2::uuid, 'community', $2::uuid) returning id::text",
            &[name, &h1],
        )
        .await;
        for m in [&botc, &boto] {
            exec(
                pool,
                "insert into agent_team_member(team_id, agent_account_id) values ($1::uuid, $2::uuid)",
                &[&id, m],
            )
            .await;
        }
        if let Some(lead) = lead {
            exec(
                pool,
                "update agent_team set lead_account_id = $2::uuid where id = $1::uuid",
                &[&id, lead],
            )
            .await;
        }
    }
    let crew = one(
        pool,
        "insert into handle_group(handle, display_name) values ('fo-crew', 'Crew') returning id::text",
        &[],
    )
    .await;
    for m in [&h1, &h2, &h3, &h4, &h5] {
        exec(
            pool,
            "insert into handle_group_member(group_id, account_id) values ($1::uuid, $2::uuid)",
            &[&crew, m],
        )
        .await;
    }
    exec(
        pool,
        "insert into channel_pref(account_id, channel_id, hidden_at) values ($1::uuid, $2::uuid, now())",
        &[&h3, &channel],
    )
    .await;
    exec(
        pool,
        "insert into session(token_hash, account_id, expires_at) values ('fo-sess', $1::uuid, now() + interval '1 day')",
        &[&h4],
    )
    .await;
    exec(
        pool,
        "insert into push_device(account_id, session_token_hash, platform, apns_env, token, prefs) \
         values ($1::uuid, 'fo-sess', 'ios', 'sandbox', $2, '{}'::jsonb)",
        &[&h4, &"a".repeat(64)],
    )
    .await;
    exec(
        pool,
        "insert into account_block(blocker_id, blocked_id) values ($1::uuid, $2::uuid)",
        &[&h5, &botc],
    )
    .await;
    World {
        channel,
        h1,
        h2,
        h4,
        botc,
    }
}

/// 글을 넣고 「누구를 부르나」 → 호출함 쓰기. 호출함 쓰기의 오류는 그대로 돌려준다.
async fn post(
    conn: &mut PgConnection,
    channel: &str,
    body: &str,
    author: &str,
    author_is_agent: bool,
    principal: Option<&str>,
) -> Result<String, sqlx::Error> {
    let message_id: String = sqlx::query_scalar(
        "insert into message (channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, $3, 'user') returning id::text",
    )
    .bind(channel)
    .bind(author)
    .bind(body)
    .fetch_one(&mut *conn)
    .await
    .unwrap();
    let input = Input {
        body,
        channel_id: channel,
        author_id: author,
        author_is_agent,
        reply_grant_thread_id: None,
        principal: principal.map(|id| Principal { id }),
        now_ms: 0,
    };
    let r = resolve(&mut *conn, &input).await.unwrap();
    let post = Post {
        channel_id: channel,
        author_id: author,
        calls_as: None,
        message_id: &message_id,
        stamp: &Stamp::unknown(WakeOrigin::HumanPost),
        told: &[],
    };
    fan_out_calls(&mut *conn, &post, &r, &mut HashSet::new()).await?;
    Ok(message_id)
}

/// 그 글이 남긴 줄을 이름으로 읽는다. 순서는 약속이 아니므로 정렬한다.
async fn rows(conn: &mut PgConnection, sql: &'static str, id: &str) -> Vec<String> {
    let mut v: Vec<String> = sqlx::query_scalar(sql)
        .bind(id)
        .fetch_all(conn)
        .await
        .unwrap();
    v.sort();
    v
}

const INBOX: &str = "select a.handle || ':' || i.reason || ':' || coalesce(t.name, '-') from inbox i \
     join account a on a.id = i.account_id left join agent_team t on t.id = i.team_id where i.message_id = $1::uuid";
const WAKE: &str = "select a.handle || ':' || w.reason || ':' || coalesce(t.name, '-') from wake w \
     join account a on a.id = w.account_id left join agent_team t on t.id = w.team_id \
     where w.message_id = $1::uuid and w.state = 'pending'";
const PUSH: &str = "select a.handle || ':' || p.reason from push_job p join account a on a.id = p.account_id \
     where p.message_id = $1::uuid";
const REVEALED: &str = "select a.handle from channel_pref c join account a on a.id = c.account_id \
     where c.channel_id = $1::uuid and c.hidden_at is null";

/// 본문, 글쓴이, 글쓴이가 에이전트인가, 턴을 깨운 사람 → 사람 inbox, 에이전트 깨움, 푸시, 되살린 채널.
type Case<'a> = (
    &'a str,
    &'a str,
    bool,
    Option<&'a str>,
    &'a [&'a str],
    &'a [&'a str],
    &'a [&'a str],
    &'a [&'a str],
);

#[tokio::test]
async fn fan_out_writes_one_line_per_recipient() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let w = world(&pool).await;
    let cases: [Case; 8] = [
        // 막은 사람(h5)과 게이트에 막힌 에이전트(boto)는 줄이 없다.
        (
            "@fo-h2 @fo-h3 @fo-h4 @fo-h5 @fo-boto 봐",
            &w.botc,
            true,
            None,
            &["fo-h2:mention:-", "fo-h3:mention:-", "fo-h4:mention:-"],
            &[],
            &["fo-h4:mention"],
            &["fo-h3"],
        ),
        // `@channel` — 글쓴이 빼고 전원. 에이전트는 범위가 「누구나」인 것만.
        (
            "@channel 공지",
            &w.h1,
            false,
            None,
            &[
                "fo-h2:mention:-",
                "fo-h3:mention:-",
                "fo-h4:mention:-",
                "fo-h5:mention:-",
            ],
            &["fo-botc:mention:-"],
            &["fo-h4:mention"],
            &["fo-h3"],
        ),
        // 집합.
        (
            "@fo-crew 모여",
            &w.botc,
            true,
            None,
            &[
                "fo-h1:mention:-",
                "fo-h2:mention:-",
                "fo-h3:mention:-",
                "fo-h4:mention:-",
            ],
            &[],
            &["fo-h4:mention"],
            &["fo-h3"],
        ),
        // 팀과 그 팀장을 함께 불러도 한 줄이고, 그 줄에 팀이 실린다.
        (
            "@fo-squad @fo-botc 함께",
            &w.h1,
            false,
            None,
            &[],
            &["fo-botc:team_mention:fo-squad"],
            &[],
            &[],
        ),
        // 팀장이 없는 팀 — 부를 수 있는 팀원에게 보통 부름으로.
        (
            "@fo-crowd 해 줘",
            &w.h2,
            false,
            None,
            &[],
            &["fo-botc:mention:-"],
            &[],
            &[],
        ),
        // 팀장이 있는 팀 — 팀장에게만.
        (
            "@fo-squad 해 줘",
            &w.h4,
            false,
            None,
            &[],
            &["fo-botc:team_mention:fo-squad"],
            &[],
            &[],
        ),
        // 두 번 불러도 한 줄, 글쓴이 자신은 없다.
        (
            "@fo-h2 @fo-h2 두 번 @fo-h1",
            &w.h1,
            false,
            None,
            &["fo-h2:mention:-"],
            &[],
            &[],
            &[],
        ),
        // 턴을 깨운 사람의 권한으로 연 부름은 줄이 선다.
        (
            "@fo-boto 일",
            &w.botc,
            true,
            Some(&w.h1),
            &[],
            &["fo-boto:mention:-"],
            &[],
            &[],
        ),
    ];
    for (body, author, author_is_agent, principal, inbox, wake, push, revealed) in cases {
        let mut tx = pool.begin().await.unwrap();
        let id = post(
            &mut tx,
            &w.channel,
            body,
            author,
            author_is_agent,
            principal,
        )
        .await
        .unwrap();
        assert_eq!(rows(&mut tx, INBOX, &id).await, inbox, "{body}: 사람 inbox");
        assert_eq!(
            rows(&mut tx, WAKE, &id).await,
            wake,
            "{body}: 에이전트 깨움"
        );
        assert_eq!(rows(&mut tx, PUSH, &id).await, push, "{body}: 푸시");
        assert_eq!(
            rows(&mut tx, REVEALED, &w.channel).await,
            revealed,
            "{body}: 되살린 채널"
        );
        tx.rollback().await.unwrap();
    }
}

/// 비공개 채널의 `@channel` 과 집합은 멤버에게만 간다. 멤버가 아닌 사람은 inbox·푸시·숨긴 채널 되살림이 모두 없고, 멤버가 아닌
/// 에이전트는 범위가 「누구나」여도 깨우지 않는다.
#[tokio::test]
async fn private_channel_fan_out_stays_inside_members() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let w = world(&pool).await;
    // 멤버는 h1·h2·botc. h3(채널을 숨김)·h4(폰이 있음)·h5·out(누구나 부르는 에이전트)은 밖이다.
    let out = agent(&pool, "fo-out", "community", &w.h1).await;
    let room = one(
        &pool,
        "insert into channel(name, kind, visibility) values ('fo-private', 'standard', 'private') returning id::text",
        &[],
    )
    .await;
    for m in [&w.h1, &w.h2, &w.botc] {
        exec(
            &pool,
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            &[&room, m],
        )
        .await;
    }
    exec(
        &pool,
        "insert into channel_pref(account_id, channel_id, hidden_at) \
         select id, $1::uuid, now() from account where handle = 'fo-h3'",
        &[&room],
    )
    .await;
    exec(
        &pool,
        "insert into handle_group_member(group_id, account_id) \
         select g.id, a.id from handle_group g, unnest(array[$1::uuid, $2::uuid]) as a(id) where g.handle = 'fo-crew'",
        &[&w.botc, &out],
    )
    .await;
    for body in ["@channel 공지", "@fo-crew 모여"] {
        // 같은 부름이 공개 채널에서는 밖의 넷에게도 간다 — 아래에서 빠지는 까닭이 멤버십뿐임을 먼저 본다.
        for (channel, inbox, wake, push, revealed) in [
            (
                &w.channel,
                &[
                    "fo-h2:mention:-",
                    "fo-h3:mention:-",
                    "fo-h4:mention:-",
                    "fo-h5:mention:-",
                ][..],
                &["fo-botc:mention:-", "fo-out:mention:-"][..],
                &["fo-h4:mention"][..],
                &["fo-h3"][..],
            ),
            (
                &room,
                &["fo-h2:mention:-"][..],
                &["fo-botc:mention:-"][..],
                &[][..],
                &[][..],
            ),
        ] {
            let mut tx = pool.begin().await.unwrap();
            let id = post(&mut tx, channel, body, &w.h1, false, None)
                .await
                .unwrap();
            let at = if channel == &room {
                "비공개"
            } else {
                "공개"
            };
            assert_eq!(
                rows(&mut tx, INBOX, &id).await,
                inbox,
                "{at} {body}: 사람 inbox"
            );
            assert_eq!(
                rows(&mut tx, WAKE, &id).await,
                wake,
                "{at} {body}: 에이전트 깨움"
            );
            assert_eq!(rows(&mut tx, PUSH, &id).await, push, "{at} {body}: 푸시");
            assert_eq!(
                rows(&mut tx, REVEALED, channel).await,
                revealed,
                "{at} {body}: 되살린 채널"
            );
            tx.rollback().await.unwrap();
        }
    }
}

/// inbox 에 넣을 권한이 없으면 호출함 쓰기는 **오류를 돌려준다** — 삼키고 「아무도 안 부름」으로 넘어가지 않는다.
/// 호출부(글 쓰기)는 이 오류로 트랜잭션 전체를 버린다.
#[tokio::test]
async fn fan_out_returns_err_without_inbox_insert() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let w = world(&pool).await;
    let mut tx = pool.begin().await.unwrap();
    for q in [
        "create role mc_no_inbox nologin",
        "grant usage on schema public to mc_no_inbox",
        "grant select on all tables in schema public to mc_no_inbox",
        "grant insert on message to mc_no_inbox",
        "grant usage on all sequences in schema public to mc_no_inbox",
        "set local role mc_no_inbox",
    ] {
        sqlx::query(q).execute(&mut *tx).await.unwrap();
    }
    let err = post(&mut tx, &w.channel, "@fo-h2 봐", &w.botc, true, None)
        .await
        .expect_err("호출함 쓰기가 inbox 권한 오류를 돌려줘야 한다");
    assert!(
        err.to_string()
            .contains("permission denied for table inbox"),
        "{err}"
    );
}
