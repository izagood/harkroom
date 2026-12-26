//! 요지판(`thread_fact`)을 실제 Postgres 로 본다 — 완료 보고 글이 선 뒤 줄 쓰기(출처는 그 글), 뒤집기, 한 줄이 거절돼도 나머지는 쓴다,
//! 남의 글·다른 스레드 글은 출처가 못 된다, 읽기는 뒤집힌 줄·출처가 지워진 줄을 뺀다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::thread_fact::{self, Fact};
use harkroom_server::core::turn_principal::Side;
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
        &[handle, kind],
    )
    .await;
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

async fn channel(pool: &PgPool, name: &str, private: bool, members: &[&str]) -> String {
    let vis = if private { "private" } else { "public" };
    let ch = one(
        pool,
        "insert into channel(name, kind, visibility) values ($1, 'standard', $2) returning id::text",
        &[name, vis],
    )
    .await;
    for m in members {
        sqlx::query(
            "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&ch)
        .bind(*m)
        .execute(pool)
        .await
        .unwrap();
    }
    ch
}

async fn say(
    pool: &PgPool,
    ch: &str,
    root: Option<&str>,
    by: &str,
    body: &str,
    meta: Value,
) -> String {
    sqlx::query_scalar::<_, String>(
        "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
         values ($1::uuid, $2::uuid, $3, 'user', $4::uuid, $5::jsonb) returning id::text",
    )
    .bind(ch)
    .bind(by)
    .bind(body)
    .bind(root)
    .bind(meta.to_string())
    .fetch_one(pool)
    .await
    .unwrap()
}

fn inner(text: &str) -> Value {
    let v: Value = serde_json::from_str(text).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn posted(id: &str) -> String {
    json!({ "content": [{ "type": "text", "text": json!({ "message": { "id": id } }).to_string() }] }).to_string()
}

fn fact(kind: &str, text: &str, condition: Option<&str>, supersedes: &[&str]) -> Fact {
    Fact {
        kind: kind.into(),
        text: text.into(),
        condition: condition.map(str::to_owned),
        supersedes: supersedes.iter().map(|s| (*s).to_owned()).collect(),
    }
}

#[tokio::test]
async fn facts_are_written_after_a_report_and_read_back() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let read = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => read.clone(),
    };
    let h = mk(&read, "tf_h", "human").await;
    let a = mk(&read, "tf_a", "agent").await;
    let b = mk(&read, "tf_b", "agent").await;
    let ch = channel(&read, "tf-pub", false, &[]).await;
    let root = say(&read, &ch, None, &h.id, "root", json!({})).await;
    let other = say(&read, &ch, None, &h.id, "other root", json!({})).await;
    let r1 = say(&read, &ch, Some(&root), &a.id, "보고 1", json!({})).await;

    // 글이 선 뒤 줄마다 쓴다 — 출처는 그 글.
    let out = inner(
        &thread_fact::after(
            Some(&w),
            &a,
            Some(&root),
            &[
                fact("measure", "p95 120ms", Some("로컬 · 표본 50"), &[]),
                fact("state", "브랜치 올림", None, &[]),
            ],
            &Side::Off,
            posted(&r1),
        )
        .await,
    );
    let first = out["facts"][0]["id"]
        .as_str()
        .unwrap_or_else(|| panic!("{out}"))
        .to_owned();
    assert!(out["facts"][1]["id"].is_string(), "{out}");
    assert_eq!(out["message"]["id"], r1);

    // 사람 계정·거절 답·쓰기 풀 없음.
    let same = thread_fact::after(
        Some(&w),
        &h,
        Some(&root),
        &[fact("state", "x", None, &[])],
        &Side::Off,
        posted(&r1),
    )
    .await;
    assert!(inner(&same).get("facts").is_none());
    let off = inner(
        &thread_fact::after(
            None,
            &a,
            Some(&root),
            &[fact("state", "x", None, &[])],
            &Side::Off,
            posted(&r1),
        )
        .await,
    );
    assert_eq!(off["facts"][0]["error"]["code"], "unavailable");

    // 남의 글·다른 스레드 글은 출처가 못 된다.
    for (who, src) in [(&b, r1.as_str()), (&a, other.as_str())] {
        let r = thread_fact::write(
            &w,
            who,
            &root,
            src,
            &fact("state", "x", None, &[]),
            &Side::Off,
        )
        .await
        .unwrap();
        assert_eq!(r.unwrap_err(), "invalid_source");
    }

    // 뒤집기 — 다른 에이전트의 새 보고가 앞 줄을 뒤집는다. 한 줄이 거절돼도 나머지는 쓴다.
    let r2 = say(&read, &ch, Some(&root), &b.id, "보고 2", json!({})).await;
    let out = inner(
        &thread_fact::after(
            Some(&w),
            &b,
            Some(&root),
            &[
                fact("measure", "p95 90ms", Some("운영 · 표본 200"), &[&first]),
                fact("caution", "y", None, &[&first]),
                fact(
                    "caution",
                    "z",
                    None,
                    &["99999999-9999-4999-8999-999999999999"],
                ),
            ],
            &Side::Off,
            posted(&r2),
        )
        .await,
    );
    assert_eq!(out["facts"][0]["superseded"], json!([first]), "{out}");
    assert_eq!(
        out["facts"][1]["error"]["code"], "already_superseded",
        "{out}"
    );
    assert_eq!(
        out["facts"][2]["error"]["code"], "unknown_supersedes",
        "{out}"
    );

    let v = thread_fact::read_for(&read, &root, false).await.unwrap();
    let texts: Vec<&str> = v["facts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["브랜치 올림", "p95 90ms"], "{v}");
    assert_eq!(v["facts"][1]["condition"], "운영 · 표본 200");
    assert_eq!(v["facts"][1]["sourceMessageId"], r2);
    assert_eq!(v["omitted"]["superseded"], 1);
    assert_eq!(
        thread_fact::read_for(&read, &root, true).await.unwrap()["facts"]
            .as_array()
            .unwrap()
            .len(),
        3
    );

    // 출처 글이 지워지면 그 줄은 읽기에서 빠진다.
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(&r2)
        .execute(&read)
        .await
        .unwrap();
    let v = thread_fact::read_for(&read, &root, false).await.unwrap();
    assert_eq!(v["facts"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(v["omitted"]["sourceDeleted"], 1);

    // 조건 없는 measure 는 표가 막는다(도구 관문 밖에서 들어와도).
    let r = thread_fact::write(
        &w,
        &a,
        &root,
        &r1,
        &fact("measure", "x", None, &[]),
        &Side::Off,
    )
    .await;
    assert!(r.is_err());
}

/// C7 — 이어 온 스레드는 앞 스레드의 살아 있는 줄을 참조로 읽는다: 줄마다 `fromThread`, 앞 스레드에서 뒤집히면 여기서도 빠진다.
/// 다른 채널의 앞 스레드는 따르지 않고, 사슬이 돌아와도 끝난다.
#[tokio::test]
async fn continued_thread_reads_live_facts_of_the_thread_before_it() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let read = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => read.clone(),
    };
    let h = mk(&read, "tc_h", "human").await;
    let a = mk(&read, "tc_a", "agent").await;
    let ch = channel(&read, "tc-pub", false, &[]).await;
    let ch2 = channel(&read, "tc-pub2", false, &[]).await;
    let old = say(&read, &ch, None, &h.id, "old", json!({})).await;
    let new = say(&read, &ch, None, &h.id, "new", json!({})).await;
    let far = say(&read, &ch2, None, &h.id, "elsewhere", json!({})).await;
    let link = |root: String, from: String| {
        let read = read.clone();
        let by = h.id.clone();
        async move {
            sqlx::query(
                "insert into thread_continuation(root_id, from_root_id, created_by) \
                 values ($1::uuid, $2::uuid, $3::uuid)",
            )
            .bind(root)
            .bind(from)
            .bind(by)
            .execute(&read)
            .await
            .unwrap();
        }
    };
    let ids = |v: &Value| -> Vec<(String, Option<String>)> {
        v["facts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                (
                    r["text"].as_str().unwrap().to_owned(),
                    r["fromThread"].as_str().map(str::to_owned),
                )
            })
            .collect()
    };
    let r_old = say(&read, &ch, Some(&old), &a.id, "보고", json!({})).await;
    let kept = thread_fact::write(
        &w,
        &a,
        &old,
        &r_old,
        &fact("state", "앞 1", None, &[]),
        &Side::Off,
    )
    .await
    .unwrap()
    .unwrap();
    let r_far = say(&read, &ch2, Some(&far), &a.id, "보고", json!({})).await;
    thread_fact::write(
        &w,
        &a,
        &far,
        &r_far,
        &fact("state", "딴 채널", None, &[]),
        &Side::Off,
    )
    .await
    .unwrap()
    .unwrap();
    let r_new = say(&read, &ch, Some(&new), &a.id, "보고", json!({})).await;
    thread_fact::write(
        &w,
        &a,
        &new,
        &r_new,
        &fact("state", "지금 1", None, &[]),
        &Side::Off,
    )
    .await
    .unwrap()
    .unwrap();

    // 잇기 전 — 이 스레드의 줄만.
    let v = thread_fact::read_for(&read, &new, false).await.unwrap();
    assert_eq!(ids(&v), vec![("지금 1".to_owned(), None)]);
    assert!(v.get("inherited").is_none(), "{v}");

    // 이으면 앞 스레드의 줄이 앞에 온다. 사슬이 돌아와도(old → new) 끝나고, 다른 채널의 앞 스레드(far)는 따르지 않는다.
    link(new.clone(), old.clone()).await;
    link(old.clone(), far.clone()).await;
    link(far.clone(), new.clone()).await;
    let v = thread_fact::read_for(&read, &new, false).await.unwrap();
    assert_eq!(
        ids(&v),
        vec![
            ("앞 1".to_owned(), Some(old.clone())),
            ("지금 1".to_owned(), None)
        ],
        "{v}"
    );
    assert_eq!(v["inherited"], json!({"threads": [old], "lines": 1}));

    // 앞 스레드에서 뒤집히면 여기서도 빠진다(복사가 아니라 참조).
    let r_old2 = say(&read, &ch, Some(&old), &a.id, "보고 2", json!({})).await;
    thread_fact::write(
        &w,
        &a,
        &old,
        &r_old2,
        &fact("state", "앞 2", None, &[kept.id.as_str()]),
        &Side::Off,
    )
    .await
    .unwrap()
    .unwrap();
    let v = thread_fact::read_for(&read, &new, false).await.unwrap();
    assert_eq!(
        ids(&v),
        vec![
            ("앞 2".to_owned(), Some(old.clone())),
            ("지금 1".to_owned(), None)
        ]
    );
}

/// C7b — `thread_chain::link` 는 한 번만 적는다: 같은 앞 스레드면 Already, 다른 스레드면 Other(지금 값) — 바꾸지 않는다.
#[tokio::test]
async fn continuation_is_written_once() {
    use harkroom_server::core::mcp::thread_chain::{self, Linked};
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let read = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => read.clone(),
    };
    let h = mk(&read, "tl_h", "human").await;
    let a = mk(&read, "tl_a", "agent").await;
    let ch = channel(&read, "tl-pub", false, &[]).await;
    let old = say(&read, &ch, None, &h.id, "old", json!({})).await;
    let other = say(&read, &ch, None, &h.id, "other", json!({})).await;
    let new = say(&read, &ch, None, &h.id, "new", json!({})).await;
    assert_eq!(
        thread_chain::link(&w, &a.id, &new, &old).await.unwrap(),
        Linked::New
    );
    assert_eq!(
        thread_chain::link(&w, &a.id, &new, &old).await.unwrap(),
        Linked::Already
    );
    assert_eq!(
        thread_chain::link(&w, &a.id, &new, &other).await.unwrap(),
        Linked::Other(old.clone())
    );
    assert_eq!(thread_chain::ancestors(&read, &new).await, vec![old]);
}
