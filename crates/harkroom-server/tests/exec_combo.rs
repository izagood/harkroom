//! API 키 연결의 쓰기 권한을 실제 스키마에서 본다(`core/exec_combo.rs`, migration 185·202). 옛 실행 조합의 읽기·쓰기는 걷어 냈다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::{Account, Auth, Via};
use harkroom_server::core::exec_combo::{self as ec, ComboError, KeyLinkInput};
use serde_json::json;
use sqlx::PgPool;

async fn mk(pool: &PgPool, handle: &str, kind: &str, role: &str) -> Account {
    let is_admin = matches!(role, "owner" | "admin");
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, $3, $4) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .bind(role)
    .bind(is_admin)
    .fetch_one(pool)
    .await
    .unwrap();
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: kind.into(),
        is_admin,
        role: role.into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

async fn agent(pool: &PgPool, handle: &str, owner: &Account) -> Account {
    let a = mk(pool, handle, "agent", "member").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&a.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    a
}

/// 비밀을 만들고 그 id 를 돌려준다 — 키 연결은 비밀을 id 로 가리킨다(202).
async fn secret(pool: &PgPool, name: &str, owner: &Account) -> String {
    sqlx::query_scalar(
        "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text",
    )
    .bind(name)
    .bind(&owner.id)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn session() -> Auth {
    Auth {
        via: Some(Via::Session),
        ..Auth::default()
    }
}

fn link_input(name: &str, secret_id: &str) -> KeyLinkInput {
    KeyLinkInput::parse(&json!({
        "name": name, "baseUrl": "https://api.example.com/v1", "secretId": secret_id
    }))
    .unwrap()
}

#[tokio::test]
async fn key_link_writes_and_permissions() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let s = session();
    let admin = mk(&pool, "xc-admin", "human", "admin").await;
    let admin2 = mk(&pool, "xc-admin2", "human", "admin").await;
    let member = mk(&pool, "xc-member", "human", "member").await;
    let bot = agent(&pool, "xc-bot", &member).await;
    let admin_key = secret(&pool, "xc-admin-key", &admin).await;
    let member_key = secret(&pool, "xc-member-key", &member).await;
    let no_key = "00000000-0000-4000-8000-00000000beef";

    // ① 관리자가 키 연결을 만들고 목록에서 본다.
    let link = ec::create_key_link(&pool, &admin, &s, &link_input("xc-link", &admin_key))
        .await
        .unwrap();
    let links = ec::list_key_links(&pool, &admin, &s).await.unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["secretName"], "xc-admin-key");
    assert_eq!(links[0]["baseUrl"], "https://api.example.com/v1");

    // ② 에이전트 계정·일반 사람은 키 연결을 못 쓰고 목록도 못 본다.
    for who in [&bot, &member] {
        assert!(matches!(
            ec::create_key_link(&pool, who, &s, &link_input("xc-no", &member_key)).await,
            Err(ComboError::Forbidden)
        ));
        assert!(matches!(
            ec::delete_key_link(&pool, who, &s, &link).await,
            Err(ComboError::Forbidden)
        ));
        assert!(matches!(
            ec::list_key_links(&pool, who, &s).await,
            Err(ComboError::Forbidden)
        ));
    }

    // ③ 남의 비밀로는 키 연결을 만들지도, 고쳐 꽂지도 못한다. 없는 비밀도 같다.
    for name in [member_key.as_str(), no_key] {
        assert!(matches!(
            ec::create_key_link(&pool, &admin, &s, &link_input("xc-steal", name)).await,
            Err(ComboError::Forbidden)
        ));
        assert!(matches!(
            ec::update_key_link(&pool, &admin, &s, &link, &link_input("xc-link", name)).await,
            Err(ComboError::Forbidden)
        ));
    }
    // 다른 관리자는 그 비밀의 소유자가 아니다 — 같은 연결을 고치지 못한다.
    assert!(matches!(
        ec::update_key_link(
            &pool,
            &admin2,
            &s,
            &link,
            &link_input("xc-link", &admin_key)
        )
        .await,
        Err(ComboError::Forbidden)
    ));
    assert_eq!(
        ec::list_key_links(&pool, &admin, &s).await.unwrap()[0]["secretName"],
        "xc-admin-key"
    );

    // ④ 남의 연결을 자기 비밀로 돌려 꽂지 못하고, 지우지도 못한다(관리자여도).
    let admin2_key = secret(&pool, "xc-admin2-key", &admin2).await;
    assert!(matches!(
        ec::update_key_link(
            &pool,
            &admin2,
            &s,
            &link,
            &link_input("xc-link", &admin2_key)
        )
        .await,
        Err(ComboError::Forbidden)
    ));
    let spare = ec::create_key_link(&pool, &admin, &s, &link_input("xc-spare", &admin_key))
        .await
        .unwrap();
    for id in [&link, &spare] {
        assert!(matches!(
            ec::delete_key_link(&pool, &admin2, &s, id).await,
            Err(ComboError::Forbidden)
        ));
    }
    assert_eq!(
        ec::list_key_links(&pool, &admin, &s).await.unwrap().len(),
        2
    );
    ec::delete_key_link(&pool, &admin, &s, &spare)
        .await
        .unwrap();

    // ⑤ 가리키던 비밀이 지워진 연결은 아무도 고치지 못하고, 다른 관리자가 치울 수 있다.
    let own = ec::create_key_link(&pool, &admin2, &s, &link_input("xc-own", &admin2_key))
        .await
        .unwrap();
    sqlx::query("delete from secret where name = 'xc-admin2-key'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        ec::update_key_link(&pool, &admin, &s, &own, &link_input("xc-own", &admin_key)).await,
        Err(ComboError::Forbidden)
    ));
    // 비밀이 지워진 연결은 id 가 비고 옛 이름만 남는다. 같은 이름의 비밀을 **다른 사람이** 새로 만들어도 다시 이어지지 않는다.
    let reborn = secret(&pool, "xc-admin2-key", &admin).await;
    assert_ne!(reborn, admin2_key);
    let orphan = ec::list_key_links(&pool, &admin, &s)
        .await
        .unwrap()
        .into_iter()
        .find(|l| l["id"] == own.as_str())
        .unwrap();
    assert!(orphan["secretId"].is_null());
    assert_eq!(orphan["secretName"], "xc-admin2-key");
    ec::delete_key_link(&pool, &admin, &s, &own).await.unwrap();

    // ⑥ 지우기 — 주인은 지우고, 없는 연결은 NotFound.
    ec::delete_key_link(&pool, &admin, &s, &link).await.unwrap();
    assert!(matches!(
        ec::delete_key_link(&pool, &admin, &s, &link).await,
        Err(ComboError::NotFound)
    ));
}
