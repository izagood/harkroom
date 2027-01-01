//! X2 — 기기가 hello·`account.pools` 로 올린 풀마다의 계정 수가 있음 줄(`credential_presence`)의 `usable`·`capacity` 로 들어가는지
//! 실제 스키마에서 본다. 수는 서버가 자르고, 남의 풀 이름은 남의 줄에 닿지 않으며, 표·권한이 없으면 쓰기만 건너뛴다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::operator_pools as op;
use serde_json::{Map, Value, json};
use sqlx::PgPool;

async fn account(pool: &PgPool, handle: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
    )
    .bind(handle)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn operator(pool: &PgPool, owner: &str, name: &str) -> String {
    sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, md5($2)) returning id::text",
    )
    .bind(owner)
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// (기기, 쓸 수 있음, 용량) — 그 주인의 「x2team」 풀 줄의 있음 줄.
async fn presence(pool: &PgPool, owner: &str) -> Vec<(String, Option<i32>, Option<i32>)> {
    sqlx::query_as(
        "select p.operator_id::text, p.usable, p.capacity from credential_presence p \
           join exec_credential c on c.id = p.credential_id \
          where c.owner_account_id = $1::uuid and c.pool_name = 'x2team' order by p.operator_id",
    )
    .bind(owner)
    .fetch_all(pool)
    .await
    .unwrap()
}

fn frame(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap()
}

async fn report(pool: &PgPool, operator: &str, f: &Map<String, Value>) -> Vec<String> {
    let pools = op::reported_pools(f);
    let sizes = |h: &str, n: &str| op::reported_presence(f, h, n);
    op::record_sized(pool, operator, &pools, &sizes, op::MAX_OPERATOR_POOL_ROWS)
        .await
        .unwrap()
}

#[tokio::test]
async fn reported_sizes_land_on_the_owners_presence_only() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let a = account(&pool, "x2-a").await;
    let b = account(&pool, "x2-b").await;
    let a1 = operator(&pool, &a, "x2-a1").await;
    let a2 = operator(&pool, &a, "x2-a2").await;
    let b1 = operator(&pool, &b, "x2-b1").await;

    let sized = |accounts: i64, usable: i64| {
        frame(json!({"type": "hello",
            "accountPools": {"claude-code": ["x2team"]},
            "accountPoolSizes": {"claude-code": {"x2team": {"accounts": accounts, "usable": usable}}}}))
    };

    // 첫 기기가 줄을 세우고 있음 줄에 수를 적는다.
    assert_eq!(report(&pool, &a1, &sized(3, 2)).await.len(), 1);
    assert_eq!(
        presence(&pool, &a).await,
        vec![(a1.clone(), Some(2), Some(3))]
    );

    // 같은 주인 둘째 기기: 새 줄 없이 있음 줄만 — 부풀린 수는 서버가 자른다.
    assert!(report(&pool, &a2, &sized(1000, 1000)).await.is_empty());
    let cap = op::MAX_POOL_CAPACITY;
    let mut want = vec![
        (a1.clone(), Some(2), Some(3)),
        (a2.clone(), Some(cap), Some(cap)),
    ];
    want.sort();
    assert_eq!(presence(&pool, &a).await, want);

    // 다른 주인 기기가 같은 이름을 올려도 A 줄에는 닿지 않는다(제 주인의 새 줄에만 선다).
    assert_eq!(report(&pool, &b1, &sized(5, 5)).await.len(), 1);
    assert_eq!(presence(&pool, &a).await, want);
    assert_eq!(
        presence(&pool, &b).await,
        vec![(b1.clone(), Some(5), Some(5))]
    );

    // 다시 올리면 수를 갈아 끼운다(로그인이 끊기면 0).
    report(&pool, &a1, &sized(3, 0)).await;
    assert!(
        presence(&pool, &a)
            .await
            .contains(&(a1.clone(), Some(0), Some(3)))
    );

    // 크기를 싣지 않는 옛 오퍼레이터는 수를 비운다(모름).
    report(
        &pool,
        &a1,
        &frame(json!({"type": "hello", "accountPools": {"claude-code": ["x2team"]}})),
    )
    .await;
    assert!(
        presence(&pool, &a)
            .await
            .contains(&(a1.clone(), None, None))
    );

    // 폐기된 기기는 있음 줄을 고치지 못한다.
    sqlx::query("update operator set revoked_at = now() where id = $1::uuid")
        .bind(&a2)
        .execute(&pool)
        .await
        .unwrap();
    report(&pool, &a2, &sized(1, 1)).await;
    assert!(
        presence(&pool, &a)
            .await
            .contains(&(a2.clone(), Some(cap), Some(cap)))
    );

    // 있음 표를 못 쓰는 DB(판올림 전 권한 없음과 같은 꼴)에서도 줄 세우기와 hello 는 그대로다 — 쓰기 실패는 삼킨다.
    // `cascade` 는 이 표를 가리키는 외래 키(`provider_usage`, 340)만 떼어 낸다.
    sqlx::raw_sql("drop table credential_presence cascade")
        .execute(&pool)
        .await
        .unwrap();
    let new_pool = frame(json!({"type": "hello",
        "accountPools": {"claude-code": ["x2side"]},
        "accountPoolSizes": {"claude-code": {"x2side": {"accounts": 1, "usable": 1}}}}));
    assert_eq!(report(&pool, &a1, &new_pool).await.len(), 1);
}

/// 보고에서 빠진 풀을 세기만 한다 — 기기마다 제 있음 줄만 보고, 세고 나서도 줄은 그대로다.
#[tokio::test]
async fn the_shadow_counts_missing_pools_and_changes_nothing() {
    use harkroom_server::core::pool_shadow::{Tally, compare, known_pools};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let a = account(&pool, "shadow-a").await;
    let a1 = operator(&pool, &a, "shadow-a1").await;
    let a2 = operator(&pool, &a, "shadow-a2").await;
    let both = frame(json!({"type": "hello",
        "accountPools": {"claude-code": ["shadow-one", "shadow-two"]}}));
    report(&pool, &a1, &both).await;
    report(&pool, &a2, &both).await;
    // 이 두 기기의 줄만 견준다 — 같은 파일의 다른 시험도 이 표에 쓴다.
    let snapshot = "select coalesce(string_agg(p::text, '|' order by p.credential_id, p.operator_id), '') from credential_presence p \
                     where p.operator_id in ($1::uuid, $2::uuid)";
    let before: String = sqlx::query_scalar(snapshot)
        .bind(&a1)
        .bind(&a2)
        .fetch_one(&pool)
        .await
        .unwrap();

    let tally = |present, would_be_absent, kept_unknown| Tally {
        present,
        would_be_absent,
        kept_unknown,
    };
    for (list, complete, want) in [
        (
            json!(["shadow-one"]),
            json!(["claude-code"]),
            tally(1, 1, 0),
        ),
        (json!([]), json!(["claude-code"]), tally(0, 2, 0)),
        (json!([]), json!([]), tally(0, 0, 2)),
    ] {
        let f = frame(json!({"type": "account.pools",
            "accountPools": {"claude-code": list}, "accountPoolsComplete": complete}));
        let known = known_pools(&f, &["claude-code"]);
        assert_eq!(compare(&pool, &a1, &known).await.unwrap(), want);
    }
    let after: String = sqlx::query_scalar(snapshot)
        .bind(&a1)
        .bind(&a2)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(before, after);
}

/// 사람이 기기에서 지운 풀 — 그 기기의 있음만 거두고, 폐기 안 된 다른 기기에 하나도 없을 때만 에이전트 할당까지 지운다.
#[tokio::test]
async fn a_pool_removed_by_hand_leaves_agents_only_when_no_device_has_it() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let owner = account(&pool, "rmpool-owner").await;
    let d1 = operator(&pool, &owner, "rmpool-d1").await;
    let d2 = operator(&pool, &owner, "rmpool-d2").await;
    let other = account(&pool, "rmpool-other").await;
    let o1 = operator(&pool, &other, "rmpool-o1").await;
    let agent: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ('rmpool-agent', 'a', 'agent') returning id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let have = |n: &[&str]| frame(json!({"type": "hello", "accountPools": {"claude-code": n}}));
    let shared = report(&pool, &d1, &have(&["rm-shared"])).await.remove(0);
    let keep = report(&pool, &d1, &have(&["rm-keep"])).await.remove(0);
    report(&pool, &d2, &have(&["rm-shared"])).await;
    let foreign = report(&pool, &o1, &have(&["rm-shared"])).await.remove(0);
    for (i, (id, default)) in [(&shared, true), (&keep, false)].into_iter().enumerate() {
        sqlx::query(
            "insert into agent_exec_credential(agent_id, credential_id, is_default, added_by, position, tier) \
             values ($1::uuid, $2::uuid, $3, $4::uuid, $5, $5 + 1)",
        )
        .bind(&agent)
        .bind(id)
        .bind(default)
        .bind(&owner)
        .bind(i as i32)
        .execute(&pool)
        .await
        .unwrap();
    }
    let assigned = async || -> Vec<(String, bool)> {
        sqlx::query_as(
            "select credential_id::text, is_default from agent_exec_credential \
              where agent_id = $1::uuid order by position",
        )
        .bind(&agent)
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let both = vec![(shared.clone(), true), (keep.clone(), false)];
    // 거두기는 그 일에 필요한 권한만 가진 역할로 돈다.
    let write = PgPool::connect(&std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or(url))
        .await
        .unwrap();
    let missing_grants =
        harkroom_server::write::missing_in(&write, op::POOL_FORGET_PRIVILEGES, &[])
            .await
            .unwrap();
    assert!(missing_grants.is_empty(), "{missing_grants:?}");
    let forget = async |op: &str, v: Value| {
        let removed = op::removed_pools_for(&frame(v), &["claude-code"]);
        op::forget_removed(&write, op, &removed).await.unwrap()
    };
    let gone = || {
        json!({"type": "account.pools", "accountPools": {"claude-code": []},
        "accountPoolsComplete": ["claude-code"], "accountPoolsRemoved": {"claude-code": ["rm-shared"]}})
    };

    // 목록에서 빠지기만 한 것은 지운 것이 아니다.
    let missing = json!({"type": "account.pools", "accountPools": {"claude-code": []},
        "accountPoolsComplete": ["claude-code"]});
    assert!(forget(&d1, missing).await.is_empty());
    assert_eq!(assigned().await, both);

    // d2 는 오래 꺼져 있어도 풀을 가진 기기다 — d1 에서 지워도 할당은 남는다.
    sqlx::query(
        "update operator set last_seen_at = now() - interval '30 days' where id = $1::uuid",
    )
    .bind(&d2)
    .execute(&pool)
    .await
    .unwrap();
    let done = forget(&d1, gone()).await;
    assert_eq!((done.len(), done[0].deleted), (1, false));
    assert_eq!(assigned().await, both);
    // 같은 보고가 되풀이돼도(표식은 붙을 때마다 다시 온다) 다른 기기의 풀을 건드리지 않는다.
    assert!(forget(&d1, gone()).await.is_empty());
    assert_eq!(assigned().await, both);

    // 마지막 기기에서 지우면 할당이 빠지고, 남은 줄이 기본이 된다. 남의 같은 이름 풀은 그대로다.
    let done = forget(&d2, gone()).await;
    assert_eq!((done.len(), done[0].deleted), (1, true));
    assert_eq!(assigned().await, vec![(keep.clone(), true)]);
    let left: bool =
        sqlx::query_scalar("select exists (select 1 from exec_credential where id = $1::uuid)")
            .bind(&foreign)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(left);
}
