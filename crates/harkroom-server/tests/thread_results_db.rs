//! s127 C — `GET /channels/{id}/threads/{rootId}/results` 를 실제 Postgres 로 본다: 결과 글만 고르기(미리보기·질문·머지·사람 칸 보고),
//! `before` 로 끝까지 넘기기, 버전 접기 칸(`artifactId`·`version`·`latestVersion`), 다른 채널 루트·못 보는 채널 막기, limit 자르기.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
use axum::extract::{Path, RawQuery, State};
use axum::http::StatusCode;
use harkroom_server::auth::{Account, Auth, RequireAccount};
use harkroom_server::core::thread_results_read::list_thread_results;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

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

async fn channel(pool: &PgPool, name: &str, members: &[&str]) -> String {
    let ch = one(
        pool,
        "insert into channel(name, kind, visibility) values ($1, 'standard', 'private') returning id::text",
        &[name],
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
    meta: Value,
    lane: &str,
) -> String {
    sqlx::query_scalar::<_, String>(
        "insert into message(channel_id, author_id, body, kind, thread_root_id, meta, lane) \
         values ($1::uuid, $2::uuid, 'b', 'user', $3::uuid, $4::jsonb, $5) returning id::text",
    )
    .bind(ch)
    .bind(by)
    .bind(root)
    .bind(meta.to_string())
    .bind(lane)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// 글에 HTML 첨부를 붙이고 그 첨부를 미리보기 `artifact` 의 `version` 으로 건다. 미리보기 id 를 돌려준다.
async fn publish(
    pool: &PgPool,
    ch: &str,
    msg: &str,
    by: &str,
    artifact: Option<&str>,
    version: i32,
) -> String {
    let att = one(
        pool,
        "insert into attachment(message_id, uploader_id, filename, content_type, size_bytes, storage_key, attached_at) \
         values ($1::uuid, $2::uuid, 'a.html', 'text/html', 10, gen_random_uuid()::text, now()) returning id::text",
        &[msg, by],
    )
    .await;
    let art = match artifact {
        Some(a) => a.to_owned(),
        None => one(
            pool,
            "insert into artifact(channel_id, title, created_by) values ($1::uuid, 't', $2::uuid) returning id::text",
            &[ch, by],
        )
        .await,
    };
    sqlx::query("insert into artifact_version(artifact_id, version, attachment_id) values ($1::uuid, $2, $3::uuid)")
        .bind(&art)
        .bind(version)
        .bind(&att)
        .execute(pool)
        .await
        .unwrap();
    art
}

#[tokio::test]
async fn results_filter_page_and_guard() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let read = PgPool::connect(&url).await.unwrap();
    let h = mk(&read, "s127c_h", "human").await;
    let a = mk(&read, "s127c_a", "agent").await;
    let out = mk(&read, "s127c_out", "human").await;
    let ch = channel(&read, "s127c", &[&h.id, &a.id]).await;
    let other = channel(&read, "s127c-other", &[&out.id]).await;
    let root = say(&read, &ch, None, &h.id, json!({}), "human").await;

    // 결과 아님: 보통 글, 작업 칸 보고.
    say(&read, &ch, Some(&root), &a.id, json!({}), "human").await;
    say(
        &read,
        &ch,
        Some(&root),
        &a.id,
        json!({"kind": "report"}),
        "work",
    )
    .await;
    // 결과: v1, ask, merge, 사람 칸 보고, v2.
    let v1 = say(&read, &ch, Some(&root), &a.id, json!({}), "work").await;
    let art = publish(&read, &ch, &v1, &a.id, None, 1).await;
    let ask = say(
        &read,
        &ch,
        Some(&root),
        &a.id,
        json!({"kind": "ask", "ask": {"options": []}}),
        "human",
    )
    .await;
    let merge = say(
        &read,
        &ch,
        Some(&root),
        &a.id,
        json!({"merge": {"pr": 1}}),
        "human",
    )
    .await;
    let report = say(
        &read,
        &ch,
        Some(&root),
        &a.id,
        json!({"kind": "report"}),
        "human",
    )
    .await;
    let v2 = say(&read, &ch, Some(&root), &a.id, json!({}), "work").await;
    publish(&read, &ch, &v2, &a.id, Some(&art), 2).await;
    // 지운 질문은 빠진다.
    let gone = say(
        &read,
        &ch,
        Some(&root),
        &a.id,
        json!({"kind": "ask"}),
        "human",
    )
    .await;
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(&gone)
        .execute(&read)
        .await
        .unwrap();

    let get = |who: &Account, ch: &str, root: &str, q: Option<&str>| {
        let (pool, who, ch, root, q) = (
            read.clone(),
            who.clone(),
            ch.to_owned(),
            root.to_owned(),
            q.map(str::to_owned),
        );
        async move {
            let res = list_thread_results(
                State(Arc::new(pool)),
                RequireAccount(who, Auth::default()),
                Path((ch, root)),
                RawQuery(q),
            )
            .await;
            let st = res.status();
            let body = axum::body::to_bytes(res.into_body(), usize::MAX)
                .await
                .unwrap();
            (
                st,
                serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null),
            )
        }
    };
    let ids = |v: &Value| -> Vec<String> {
        v["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["id"].as_str().unwrap().to_owned())
            .collect()
    };

    let (st, all) = get(&h, &ch, &root, None).await;
    assert_eq!(st, StatusCode::OK, "{all}");
    assert_eq!(
        ids(&all),
        vec![
            v1.clone(),
            ask.clone(),
            merge.clone(),
            report.clone(),
            v2.clone()
        ]
    );
    assert_eq!(all["hasMore"], false);
    assert_eq!(all["nextBefore"], Value::Null);
    let first = &all["messages"][0]["result"];
    assert_eq!(first["kind"], "artifact");
    assert_eq!(first["artifacts"][0]["artifactId"], art.as_str());
    assert_eq!(first["artifacts"][0]["version"], 1);
    assert_eq!(first["artifacts"][0]["latestVersion"], 2);
    assert_eq!(first["artifacts"][0]["isLatest"], false);
    assert_eq!(
        all["messages"][4]["result"]["artifacts"][0]["isLatest"],
        true
    );
    assert_eq!(all["messages"][1]["result"]["kind"], "ask");
    assert_eq!(all["messages"][2]["result"]["kind"], "merge");
    assert_eq!(all["messages"][3]["result"]["kind"], "report");

    // before 로 끝까지 — 2 줄씩.
    let (_, p1) = get(&h, &ch, &root, Some("limit=2")).await;
    assert_eq!(ids(&p1), vec![report.clone(), v2.clone()]);
    assert_eq!(p1["hasMore"], true);
    let c1 = p1["nextBefore"].as_i64().unwrap();
    let (_, p2) = get(&h, &ch, &root, Some(&format!("limit=2&before={c1}"))).await;
    assert_eq!(ids(&p2), vec![ask.clone(), merge.clone()]);
    let c2 = p2["nextBefore"].as_i64().unwrap();
    let (_, p3) = get(&h, &ch, &root, Some(&format!("limit=2&before={c2}"))).await;
    assert_eq!(ids(&p3), vec![v1.clone()]);
    assert_eq!(p3["hasMore"], false);

    // limit 은 500 으로 잘린다(거절하지 않는다). 0·음수·글자는 400.
    assert_eq!(
        get(&h, &ch, &root, Some("limit=100000")).await.0,
        StatusCode::OK
    );
    assert_eq!(
        get(&h, &ch, &root, Some("limit=0")).await.0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        get(&h, &ch, &root, Some("before=x")).await.0,
        StatusCode::BAD_REQUEST
    );

    // 못 보는 채널 403, 내 채널 경로에 남의 채널 루트·답글 id 를 넣으면 404, uuid 아님 400.
    assert_eq!(get(&out, &ch, &root, None).await.0, StatusCode::FORBIDDEN);
    let foreign = say(&read, &other, None, &out.id, json!({}), "human").await;
    assert_eq!(get(&h, &ch, &foreign, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        get(&out, &other, &root, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(get(&h, &ch, &v1, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        get(&h, "nope", &root, None).await.0,
        StatusCode::BAD_REQUEST
    );
}
