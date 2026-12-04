//! 머지 거절 카드의 [이 스레드로 위임장 만들고 더하기](`approve_new_mandate`)를 세울지 정하는 판정(`CARD_THREAD_OPEN_SQL`)이
//! 실제로 그 버튼을 눌렀을 때 도는 위임장 세우기(`mandate_for_card_thread`)와 같은 답을 내는지 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 의 `scripts/db-tests.sh` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
//!
//! 재현: 머리 글은 소유자가 썼지만 그 머리의 위임장이 이미 끝났으면, 판정은 「세울 수 있다」고 답해 버튼이 주 버튼으로 섰고
//! 누르면 늘 409 `mandate_unavailable` 이었다. 판정이 끝난 위임장도 보아야 두 답이 맞는다.
use harkroom_server::core::mandate_card_thread::mandate_for_card_thread;
use harkroom_server::core::permission_card::CARD_THREAD_OPEN_SQL;
use sqlx::PgPool;
use std::sync::atomic::{AtomicUsize, Ordering};

async fn pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(PgPool::connect(&url).await.unwrap())
}

fn tag() -> String {
    static N: AtomicUsize = AtomicUsize::new(0);
    let ns = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(
        "{}{}{}",
        std::process::id(),
        ns % 1_000_000_000,
        N.fetch_add(1, Ordering::SeqCst)
    )
}

struct Fx {
    owner: String,
    other: String,
    channel: String,
}

async fn fixture(pool: &PgPool) -> Fx {
    let t = tag();
    let mut ids = Vec::new();
    for (h, kind) in [
        (format!("cto-o-{t}"), "human"),
        (format!("cto-h-{t}"), "human"),
        (format!("cto-a-{t}"), "agent"),
    ] {
        let id: String = sqlx::query_scalar(
            "insert into account(handle, display_name, kind, login_id) \
             values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
        )
        .bind(&h)
        .bind(kind)
        .fetch_one(pool)
        .await
        .unwrap();
        ids.push(id);
    }
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&ids[2])
    .bind(&ids[0])
    .execute(pool)
    .await
    .unwrap();
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
    )
    .bind(format!("cto-c-{t}"))
    .fetch_one(pool)
    .await
    .unwrap();
    Fx {
        owner: ids[0].clone(),
        other: ids[1].clone(),
        channel,
    }
}

async fn root(pool: &PgPool, f: &Fx, author: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, '머지해 줘', 'user') returning id::text",
    )
    .bind(&f.channel)
    .bind(author)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 그 머리에 위임장 행을 세운다. `ended` 면 끝난 행, `stamp` 면 머리 글 키도 그 행으로 적는다.
async fn mandate(pool: &PgPool, f: &Fx, head: &str, ended: bool, stamp: bool) {
    let id: String = sqlx::query_scalar(
        "insert into mandate(owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id, last_activity_at, ended_at, end_reason) \
         values ($1::uuid, $1::uuid, $2::uuid, $3::uuid, $2::uuid, now() - interval '1 hour', \
                 case when $4 then now() - interval '30 minutes' end, case when $4 then 'idle' end) returning id::text",
    )
    .bind(&f.owner)
    .bind(head)
    .bind(&f.channel)
    .bind(ended)
    .fetch_one(pool)
    .await
    .unwrap();
    if stamp {
        sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
            .bind(head)
            .bind(&id)
            .execute(pool)
            .await
            .unwrap();
    }
}

async fn open(pool: &PgPool, f: &Fx, head: &str) -> bool {
    sqlx::query_scalar(CARD_THREAD_OPEN_SQL)
        .bind(head)
        .bind(&f.channel)
        .bind(&f.owner)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// 소유자가 [위임장 만들고 더하기]를 눌렀을 때 위임장이 서는가 — 판정만 보고 되돌린다.
async fn press_makes_mandate(pool: &PgPool, f: &Fx, head: &str) -> bool {
    let mut tx = pool.begin().await.unwrap();
    let now: String = sqlx::query_scalar("select now()::text")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let made = mandate_for_card_thread(&mut tx, &f.owner, &f.owner, &f.channel, head, &now)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    made.is_some()
}

/// (장면, 머리 작성자가 소유자인가, 위임장: None=없음 / Some((끝남, 머리 키 적음)), 기대 판정)
type Case = (&'static str, bool, Option<(bool, bool)>, bool);

#[tokio::test]
async fn card_thread_open_matches_mandate_for_card_thread() {
    let Some(pool) = pool().await else { return };
    let f = fixture(&pool).await;

    // (장면, 머리 작성자가 소유자인가, 위임장: None=없음 / Some((끝남, 머리 키 적음)), 기대 판정)
    let cases: [Case; 6] = [
        ("소유자 머리 · 위임장 없음", true, None, true),
        (
            "소유자 머리 · 머리 키 → 살아 있는 위임장",
            true,
            Some((false, true)),
            true,
        ),
        (
            "소유자 머리 · 머리 키 → 끝난 위임장(재현)",
            true,
            Some((true, true)),
            false,
        ),
        (
            "소유자 머리 · 키 없음 + 끝난 위임장 행(재현)",
            true,
            Some((true, false)),
            false,
        ),
        ("다른 사람 머리 · 위임장 없음", false, None, false),
        (
            "다른 사람 머리 · 머리 키 → 끝난 위임장",
            false,
            Some((true, true)),
            false,
        ),
    ];
    for (name, owner_head, m, want) in cases {
        let author = if owner_head {
            f.owner.clone()
        } else {
            f.other.clone()
        };
        let head = root(&pool, &f, &author).await;
        if let Some((ended, stamp)) = m {
            mandate(&pool, &f, &head, ended, stamp).await;
        }
        let got = open(&pool, &f, &head).await;
        assert_eq!(got, want, "판정 · {name}");
        // 버튼을 세운다고 답한 곳에서만 누름이 위임장을 세운다 — 세운다고 해 놓고 409 가 나는 장면이 없어야 한다.
        assert_eq!(
            press_makes_mandate(&pool, &f, &head).await,
            got,
            "판정 = 누름 결과 · {name}"
        );
    }
}
