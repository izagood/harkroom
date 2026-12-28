//! 머지 거절 카드의 [이 스레드로 위임장 만들고 더하기](`approve_new_mandate`)를 세울지 정하는 판정(`CARD_THREAD_OPEN_SQL`)이
//! 실제로 그 버튼을 눌렀을 때 도는 위임장 세우기(`mandate_for_card_thread`)와 같은 답을 내는지 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 의 `scripts/db-tests.sh` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
//!
//! 재현: 머리 글은 소유자가 썼지만 그 머리의 위임장이 이미 끝났으면, 판정은 「세울 수 있다」고 답해 버튼이 주 버튼으로 섰고
//! 누르면 늘 409 `mandate_unavailable` 이었다. S2 B(마이그레이션 227 로 `root_message_id` unique 를 지움) 뒤에는 끝난 위임장 스레드에서도
//! 누름이 새 위임장을 세우므로 판정도 「세울 수 있다」다 — 두 답이 계속 같아야 한다.
use harkroom_server::core::mandate_card_thread::mandate_for_card_thread;
use harkroom_server::core::permission_card::{CARD_THREAD_ENDED_SQL, CARD_THREAD_OPEN_SQL};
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
async fn mandate(pool: &PgPool, f: &Fx, head: &str, ended: bool, stamp: bool) -> String {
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
    id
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
            "소유자 머리 · 머리 키 → 끝난 위임장(S2 B: 새 위임장)",
            true,
            Some((true, true)),
            true,
        ),
        (
            "소유자 머리 · 키 없음 + 끝난 위임장 행(S2 B: 새 위임장)",
            true,
            Some((true, false)),
            true,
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

async fn set_role(pool: &PgPool, id: &str, role: &str) {
    sqlx::query(
        "update account set role = $2, is_admin = $2 in ('owner', 'admin') where id = $1::uuid",
    )
    .bind(id)
    .bind(role)
    .execute(pool)
    .await
    .unwrap();
}

/// 남이 연 스레드 — 에이전트 소유자가 워크스페이스 owner·admin 이면 위임장을 세우고, member·guest 면 그대로 막힌다. 판정과 누름은 늘 같다.
#[tokio::test]
async fn only_an_admin_owner_opens_a_mandate_on_anothers_thread() {
    let Some(pool) = pool().await else { return };
    let f = fixture(&pool).await;
    for (role, want) in [
        ("owner", true),
        ("admin", true),
        ("member", false),
        ("guest", false),
    ] {
        set_role(&pool, &f.owner, role).await;
        let head = root(&pool, &f, &f.other).await;
        assert_eq!(open(&pool, &f, &head).await, want, "판정 · {role}");
        assert_eq!(
            press_makes_mandate(&pool, &f, &head).await,
            want,
            "누름 · {role}"
        );
        // 끝난 위임장이 걸린 남의 머리도 같다.
        mandate(&pool, &f, &head, true, true).await;
        assert_eq!(open(&pool, &f, &head).await, want, "끝남 판정 · {role}");
        assert_eq!(
            press_makes_mandate(&pool, &f, &head).await,
            want,
            "끝남 누름 · {role}"
        );
    }

    // 꺼진 관리자, 자동화 글, 지운 글에는 세우지 않는다.
    set_role(&pool, &f.owner, "admin").await;
    for (name, sql) in [
        (
            "자동화 글",
            "update message set meta = '{\"automation\": {}}' where id = $1::uuid",
        ),
        (
            "지운 글",
            "update message set deleted_at = now() where id = $1::uuid",
        ),
    ] {
        let head = root(&pool, &f, &f.other).await;
        sqlx::query(sql).bind(&head).execute(&pool).await.unwrap();
        assert!(!open(&pool, &f, &head).await, "판정 · {name}");
        assert!(
            !press_makes_mandate(&pool, &f, &head).await,
            "누름 · {name}"
        );
    }
    let head = root(&pool, &f, &f.other).await;
    sqlx::query("update account set disabled_at = now() where id = $1::uuid")
        .bind(&f.owner)
        .execute(&pool)
        .await
        .unwrap();
    assert!(!open(&pool, &f, &head).await, "판정 · 꺼진 관리자");
    assert!(
        !press_makes_mandate(&pool, &f, &head).await,
        "누름 · 꺼진 관리자"
    );
}

/// 남의 머리에 다른 사람의 살아 있는 위임장(그 사람이 주인이거나, 그 사람이 맡긴 것)이 걸려 있으면 관리자도 잇지 못한다 — 버튼도 없다.
#[tokio::test]
async fn an_admin_does_not_take_over_anothers_live_mandate() {
    let Some(pool) = pool().await else { return };
    let f = fixture(&pool).await;
    set_role(&pool, &f.owner, "admin").await;
    for (name, owner) in [("남이 주인", &f.other), ("남이 맡김", &f.owner)] {
        for stamp in [true, false] {
            let head = root(&pool, &f, &f.other).await;
            let id = mandate(&pool, &f, &head, false, stamp).await;
            sqlx::query("update mandate set owner_account_id = $2::uuid, delegator_account_id = $3::uuid where id = $1::uuid")
                .bind(&id)
                .bind(owner)
                .bind(&f.other)
                .execute(&pool)
                .await
                .unwrap();
            assert!(!open(&pool, &f, &head).await, "판정 · {name} · {stamp}");
            assert!(
                !press_makes_mandate(&pool, &f, &head).await,
                "누름 · {name} · {stamp}"
            );
        }
    }
}

/// 소유자가 아닌 관리자는 넓히지 않는다 — 남이 연 스레드에서 남의 에이전트에게 맡기지 못한다(C-3 그대로).
#[tokio::test]
async fn an_admin_who_is_not_the_agents_owner_stays_refused() {
    let Some(pool) = pool().await else { return };
    let f = fixture(&pool).await;
    set_role(&pool, &f.other, "admin").await;
    let head = root(&pool, &f, &f.owner).await;
    let mut tx = pool.begin().await.unwrap();
    let now: String = sqlx::query_scalar("select now()::text")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let made = mandate_for_card_thread(&mut tx, &f.owner, &f.other, &f.channel, &head, &now)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert!(made.is_none());
}

/// S2 B — 끝난 위임장 스레드에서 누르면 새 위임장이 서고, 끝난 행은 기록으로 남고, 머리 키는 새 위임장으로 옮겨진다.
/// 머리 키가 **다른 스레드의** 끝난 위임장을 가리켜도(에이전트 글이 원인 임대의 키를 물려받은 머리) 같다.
#[tokio::test]
async fn press_on_ended_thread_starts_new_mandate_and_moves_root_key() {
    let Some(pool) = pool().await else { return };
    let f = fixture(&pool).await;
    // (장면, 머리 키: 0=끝난 자기 위임장 / 1=키 없음+끝난 자기 행 / 2=다른 스레드의 끝난 위임장)
    for (name, kind) in [
        ("머리 키 → 끝난 위임장", 0),
        ("키 없음 + 끝난 행", 1),
        ("머리 키 → 다른 스레드의 끝난 위임장", 2),
    ] {
        let head = root(&pool, &f, &f.owner).await;
        let old = match kind {
            0 => mandate(&pool, &f, &head, true, true).await,
            1 => mandate(&pool, &f, &head, true, false).await,
            _ => {
                let other = root(&pool, &f, &f.owner).await;
                let id = mandate(&pool, &f, &other, true, true).await;
                sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
                    .bind(&head)
                    .bind(&id)
                    .execute(&pool)
                    .await
                    .unwrap();
                id
            }
        };
        assert!(open(&pool, &f, &head).await, "판정 · {name}");
        let mut tx = pool.begin().await.unwrap();
        let now: String = sqlx::query_scalar("select now()::text")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        let made = mandate_for_card_thread(&mut tx, &f.owner, &f.owner, &f.channel, &head, &now)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("누름이 위임장을 세우지 못했다 · {name}"));
        tx.commit().await.unwrap();
        assert!(made.inserted, "새 행 · {name}");
        assert_ne!(made.mandate_id, old, "끝난 위임장을 잇지 않는다 · {name}");
        let (key, live, ended_kept): (Option<String>, bool, bool) = sqlx::query_as(
            "select h.mandate_id::text, \
                    exists (select 1 from mandate d where d.id = h.mandate_id and d.ended_at is null and d.root_message_id = h.id), \
                    exists (select 1 from mandate d where d.id = $2::uuid and d.ended_at is not null) \
               from message h where h.id = $1::uuid",
        )
        .bind(&head)
        .bind(&old)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            key.as_deref(),
            Some(made.mandate_id.as_str()),
            "머리 키 · {name}"
        );
        assert!(live, "머리 키가 이 머리의 살아 있는 위임장 · {name}");
        assert!(ended_kept, "끝난 행은 기록으로 남는다 · {name}");
        // 같은 머리로 다시 누르면 새로 세우지 않고 잇는다(살아 있는 행은 머리당 하나).
        let mut tx = pool.begin().await.unwrap();
        let again = mandate_for_card_thread(&mut tx, &f.owner, &f.owner, &f.channel, &head, &now)
            .await
            .unwrap()
            .unwrap();
        tx.rollback().await.unwrap();
        assert_eq!(again.mandate_id, made.mandate_id, "다시 누름 · {name}");
        assert!(!again.inserted, "다시 누름은 잇기 · {name}");
    }
}

/// S2 B — 판정은 머리 글 하나만 본다. 답글의 위임 키(운영 C4 셈의 답글 a1·a2·b 갈래: 남의 스레드 키, 키 없음)는 판정을 바꾸지 않는다.
#[tokio::test]
async fn card_thread_open_ignores_reply_keys() {
    let Some(pool) = pool().await else { return };
    let f = fixture(&pool).await;
    let head = root(&pool, &f, &f.owner).await;
    let own = mandate(&pool, &f, &head, false, true).await;
    let other = root(&pool, &f, &f.owner).await;
    let foreign = mandate(&pool, &f, &other, true, true).await;
    let before = open(&pool, &f, &head).await;
    // 답글 셋: 남의(끝난) 위임장 키 · 키 없음 · 자기 위임장 키.
    for key in [Some(&foreign), None, Some(&own)] {
        sqlx::query(
            "insert into message(channel_id, author_id, body, kind, thread_root_id, mandate_id) \
             values ($1::uuid, $2::uuid, '답글', 'user', $3::uuid, $4::uuid)",
        )
        .bind(&f.channel)
        .bind(&f.owner)
        .bind(&head)
        .bind(key)
        .execute(&pool)
        .await
        .unwrap();
    }
    assert!(before);
    assert_eq!(
        open(&pool, &f, &head).await,
        before,
        "답글 키는 판정을 바꾸지 않는다"
    );
    assert!(press_makes_mandate(&pool, &f, &head).await);
}

/// 운영 C4 셈(머리·답글 위임 키 어긋남 갈래)의 SQL 을 이 채널로 좁혀 다시 쓴다 — 갈래마다 가짜 행을 하나씩 세우고 셈이 그 수를 내는지,
/// 그리고 227 뒤 같은 머리에 끝난 행과 살아 있는 행이 함께 있어도 셈이 깨지지 않는지 본다(b 갈래는 그때 둘 다 잡힐 수 있다).
const C4_SQL: &str = "with x as (select case when m.thread_root_id is null then 'root' else 'reply' end as line, m.id, m.mandate_id, \
       coalesce(m.thread_root_id, m.id) as root_id from message m where m.channel_id = $1::uuid), \
     t as ( \
  select x.line, 'a1' as br, x.id from x join mandate md on md.id = x.mandate_id where md.root_message_id is distinct from x.root_id \
     and not exists (select 1 from mandate o where o.root_message_id = x.root_id) \
  union all select x.line, 'a2', x.id from x join mandate md on md.id = x.mandate_id where md.root_message_id is distinct from x.root_id \
     and exists (select 1 from mandate o where o.root_message_id = x.root_id) \
  union all select x.line, 'b_ended', x.id from x where x.mandate_id is null \
     and exists (select 1 from mandate md where md.root_message_id = x.root_id and md.ended_at is not null) \
  union all select x.line, 'b_live', x.id from x where x.mandate_id is null \
     and exists (select 1 from mandate md where md.root_message_id = x.root_id and md.ended_at is null) \
  union all select x.line, 'c', x.id from x join mandate md on md.id = x.mandate_id where md.ended_at is not null \
  union all select x.line, 'd', x.id from x join mandate md on md.id = x.mandate_id left join message rm on rm.id = md.root_message_id \
     where rm.id is null or rm.thread_root_id is not null) \
select line || ':' || br, count(*) from t group by 1 order by 1";

async fn c4(pool: &PgPool, f: &Fx) -> Vec<(String, i64)> {
    sqlx::query_as(C4_SQL)
        .bind(&f.channel)
        .fetch_all(pool)
        .await
        .unwrap()
}

async fn reply(pool: &PgPool, f: &Fx, head: &str, key: Option<&str>) {
    sqlx::query(
        "insert into message(channel_id, author_id, body, kind, thread_root_id, mandate_id) \
         values ($1::uuid, $2::uuid, '답글', 'user', $3::uuid, $4::uuid)",
    )
    .bind(&f.channel)
    .bind(&f.owner)
    .bind(head)
    .bind(key)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn c4_branches_count_and_card_open_follows_root_only() {
    let Some(pool) = pool().await else { return };
    let f = fixture(&pool).await;
    // 스레드 Y: 끝난 위임장(머리 키 있음) — (c) 머리 1.
    let y = root(&pool, &f, &f.owner).await;
    let ym = mandate(&pool, &f, &y, true, true).await;
    // 스레드 X: 자기 위임장 없이 머리 키가 Y 의 위임장(에이전트 글이 원인 임대 키를 물려받은 꼴) — root a1 + (c).
    let x = root(&pool, &f, &f.owner).await;
    sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
        .bind(&x)
        .bind(&ym)
        .execute(&pool)
        .await
        .unwrap();
    // X 의 답글: Y 키(답글 a1 + c).
    reply(&pool, &f, &x, Some(ym.as_str())).await;
    // 스레드 Z: 살아 있는 자기 위임장 — 답글 하나는 Y 키(답글 a2 + c), 하나는 키 없음(답글 b_live).
    let z = root(&pool, &f, &f.owner).await;
    mandate(&pool, &f, &z, false, true).await;
    reply(&pool, &f, &z, Some(ym.as_str())).await;
    reply(&pool, &f, &z, None).await;
    // Y 의 키 없는 답글(답글 b_ended).
    reply(&pool, &f, &y, None).await;

    let want = |v: &[(&str, i64)]| {
        v.iter()
            .map(|(k, n)| (k.to_string(), *n))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        c4(&pool, &f).await,
        want(&[
            ("reply:a1", 1),
            ("reply:a2", 1),
            ("reply:b_ended", 1),
            ("reply:b_live", 1),
            ("reply:c", 2),
            ("root:a1", 1),
            ("root:c", 2),
        ])
    );
    // 판정은 머리만 본다: 셋 다 소유자 머리라 열려 있고, 누름 결과와 같다(X 는 Y 의 끝난 키를 갖고 있어도 새 위임장이 선다).
    for (name, head) in [("X", &x), ("Y", &y), ("Z", &z)] {
        let got = open(&pool, &f, head).await;
        assert!(got, "판정 · {name}");
        assert_eq!(
            press_makes_mandate(&pool, &f, head).await,
            got,
            "판정 = 누름 · {name}"
        );
    }
    // 227 뒤: Y 에 새 위임장이 서면 같은 머리에 끝난 행·살아 있는 행이 함께 있다 — 셈은 돌고, Y 의 키 없는 답글은 b_ended·b_live 둘 다 잡힌다.
    let mut tx = pool.begin().await.unwrap();
    let now: String = sqlx::query_scalar("select now()::text")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    mandate_for_card_thread(&mut tx, &f.owner, &f.owner, &f.channel, &y, &now)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    let after = c4(&pool, &f).await;
    assert!(after.contains(&("reply:b_ended".into(), 1)), "{after:?}");
    assert!(after.contains(&("reply:b_live".into(), 2)), "{after:?}");
    // Y 머리 키가 새 위임장으로 옮겨져 root c 가 하나 준다.
    assert!(after.contains(&("root:c".into(), 1)), "{after:?}");
}

async fn ended(pool: &PgPool, head: &str) -> bool {
    sqlx::query_scalar(CARD_THREAD_ENDED_SQL)
        .bind(head)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// B3 — 카드 안내 `standingNote: mandate_ended` 의 판정. 살아 있는 위임장이 이 머리에 있으면(뿌리 행이든 머리 키든) 끝난 것이 아니고,
/// 끝난 흔적(머리 키 → 끝난 위임장, 또는 이 머리에 뿌리를 둔 끝난 행)이 있어야 끝난 것이다. 끝난 뒤 새 위임장이 서면 다시 끝나지 않은 것이다.
#[tokio::test]
async fn card_thread_ended_follows_live_and_ended_mandates() {
    let Some(pool) = pool().await else { return };
    let f = fixture(&pool).await;
    // 위임장 없음
    let head = root(&pool, &f, &f.owner).await;
    assert!(!ended(&pool, &head).await, "위임장 없음");
    // 살아 있는 위임장(머리 키)
    let head = root(&pool, &f, &f.owner).await;
    mandate(&pool, &f, &head, false, true).await;
    assert!(!ended(&pool, &head).await, "살아 있음");
    // 머리 키 → 끝난 위임장
    let head = root(&pool, &f, &f.owner).await;
    mandate(&pool, &f, &head, true, true).await;
    assert!(ended(&pool, &head).await, "머리 키 → 끝남");
    // 키 없음 + 끝난 행
    let head = root(&pool, &f, &f.owner).await;
    mandate(&pool, &f, &head, true, false).await;
    assert!(ended(&pool, &head).await, "키 없음 + 끝난 행");
    // 끝난 행 + 새로 선 살아 있는 행(머리 키는 아직 끝난 것) — 누름이 살아 있는 행을 잇는다
    let head = root(&pool, &f, &f.owner).await;
    mandate(&pool, &f, &head, true, true).await;
    mandate(&pool, &f, &head, false, false).await;
    assert!(!ended(&pool, &head).await, "끝난 행 + 살아 있는 행");
    // 머리 키 → 다른 스레드의 살아 있는 위임장(에이전트 글이 물려받은 키)
    let head = root(&pool, &f, &f.owner).await;
    let other = root(&pool, &f, &f.owner).await;
    let live = mandate(&pool, &f, &other, false, true).await;
    sqlx::query("update message set mandate_id = $2::uuid where id = $1::uuid")
        .bind(&head)
        .bind(&live)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        !ended(&pool, &head).await,
        "머리 키 → 다른 스레드의 살아 있는 위임장"
    );
    // 그래도 이 스레드의 위임장을 세울 수 있고, 다른 스레드의 것은 그대로다. 이 머리에 끝난 행이 있으면 끝난 스레드다.
    assert!(open(&pool, &f, &head).await);
    assert!(press_makes_mandate(&pool, &f, &head).await);
    mandate(&pool, &f, &head, true, false).await;
    assert!(ended(&pool, &head).await, "다른 스레드의 키 + 끝난 행");
    // 끝난 스레드에서 누름이 새 위임장을 세우면 더는 끝나지 않은 것이다
    let head = root(&pool, &f, &f.owner).await;
    mandate(&pool, &f, &head, true, true).await;
    assert!(ended(&pool, &head).await);
    let mut tx = pool.begin().await.unwrap();
    let now: String = sqlx::query_scalar("select now()::text")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    mandate_for_card_thread(&mut tx, &f.owner, &f.owner, &f.channel, &head, &now)
        .await
        .unwrap()
        .expect("새 위임장");
    tx.commit().await.unwrap();
    assert!(!ended(&pool, &head).await, "새 위임장이 선 뒤");
}
