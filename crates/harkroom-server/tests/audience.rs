//! 받는 사람 계산(`core::audience`) — 이벤트를 **누가 받나**를 실제 스키마에서 본다. 공개·비공개·DM·없는 채널마다 세 답(내용을 받는 사람·
//! 목록이 바뀌는 사람·목록에서 사라진 사람)을 admin·멤버·나간 사람·바깥 사람으로 가른다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::audience::{
    Audience, audience_for, channel_list_audience, channel_list_lost_audience,
};
use sqlx::PgPool;

async fn human(pool: &PgPool, handle: &str, admin: bool) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, case when $2 then 'admin' else 'member' end, $2) returning id::text",
    )
    .bind(handle)
    .bind(admin)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 채널 하나와 그 멤버들.
async fn channel(
    pool: &PgPool,
    name: &str,
    kind: &str,
    visibility: &str,
    members: &[&str],
) -> String {
    let id: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility) values ($1, $2, $3) returning id::text",
    )
    .bind(name)
    .bind(kind)
    .bind(visibility)
    .fetch_one(pool)
    .await
    .unwrap();
    for m in members {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&id)
        .bind(m)
        .execute(pool)
        .await
        .unwrap();
    }
    id
}

/// 순서는 약속이 아니므로 정렬해 견준다.
fn accounts(ids: &[&str]) -> Audience {
    sorted(Audience::Accounts(
        ids.iter().map(|s| s.to_string()).collect(),
    ))
}

fn sorted(a: Audience) -> Audience {
    match a {
        Audience::All => Audience::All,
        Audience::Accounts(mut ids) => {
            ids.sort();
            Audience::Accounts(ids)
        }
    }
}

#[tokio::test]
async fn audience_by_channel_kind() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let admin = human(&pool, "aud-admin", true).await;
    let m1 = human(&pool, "aud-m1", false).await;
    let m2 = human(&pool, "aud-m2", false).await;
    let leaver = human(&pool, "aud-leaver", false).await;
    let outsider = human(&pool, "aud-outsider", false).await;

    // 공개 채널에 멤버로 들어간 사람이 있어도 전원이다.
    let public = channel(&pool, "aud-pub", "standard", "public", &[&m2]).await;
    let private = channel(&pool, "aud-priv", "standard", "private", &[&m1, &leaver]).await;
    sqlx::query("delete from channel_member where channel_id = $1::uuid and account_id = $2::uuid")
        .bind(&private)
        .bind(&leaver)
        .execute(&pool)
        .await
        .unwrap();
    let dm = channel(&pool, "aud-dm", "dm", "private", &[&m1, &m2]).await;
    let missing = "00000000-0000-4000-8000-000000000000".to_string();

    // (채널, 내용을 받는 사람, 목록이 바뀌는 사람, 목록에서 사라진 사람)
    let cases = [
        ("공개", &public, Audience::All, Audience::All, accounts(&[])),
        // admin 은 목록에서 보지만 내용은 받지 않는다.
        (
            "비공개",
            &private,
            accounts(&[&m1]),
            accounts(&[&admin, &m1]),
            accounts(&[&m2, &leaver, &outsider]),
        ),
        // DM 은 admin 에게도 목록에 없다.
        (
            "DM",
            &dm,
            accounts(&[&m1, &m2]),
            accounts(&[&m1, &m2]),
            accounts(&[&admin, &leaver, &outsider]),
        ),
        (
            "없는 채널",
            &missing,
            Audience::All,
            Audience::All,
            accounts(&[]),
        ),
    ];
    for (name, ch, content, list, lost) in cases {
        let got = sorted(audience_for(&pool, ch).await.unwrap());
        assert_eq!(got, content, "{name}: 내용을 받는 사람");
        let got = sorted(channel_list_audience(&pool, ch).await.unwrap());
        assert_eq!(got, list, "{name}: 목록이 바뀌는 사람");
        let got = channel_list_lost_audience(&pool, ch).await.unwrap();
        assert_eq!(
            sorted(Audience::Accounts(got)),
            lost,
            "{name}: 목록에서 사라진 사람"
        );
    }
}
