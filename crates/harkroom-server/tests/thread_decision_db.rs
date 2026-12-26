//! EC5 결정 장부(`thread.decision`)를 실제 Postgres 로 본다 — 근거 글 검증(이 스레드 · 위임 사슬 위쪽 · 채널 가시성),
//! 원문 구간 자르기, 뒤집기, 단계 범위 빠짐, 읽는 계정이 못 보는 채널의 구간 가리기.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI `db-tests` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::thread_decision::answer;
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

#[tokio::test]
async fn ledger_validates_sources_and_reads_spans() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let read = PgPool::connect(&url).await.unwrap();
    // 쓰기는 `THREAD_DECISION_PRIVILEGES` 만 가진 역할로(db-test-grants.sh 가 넘긴다 — 없으면 관리 연결).
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => read.clone(),
    };
    let h = mk(&read, "ec5_h", "human").await;
    let a = mk(&read, "ec5_a", "agent").await;
    let b = mk(&read, "ec5_b", "agent").await;
    let pubc = channel(&read, "ec5-pub", false, &[]).await;
    // 위쪽 사슬 채널 — 사람과 a 만 본다.
    let up = channel(&read, "ec5-up", true, &[&h.id, &a.id]).await;
    // 사람만 보는 채널.
    let solo = channel(&read, "ec5-solo", true, &[&h.id]).await;

    let root = say(&read, &pubc, None, &h.id, "root", json!({})).await;
    let m1 = say(
        &read,
        &pubc,
        Some(&root),
        &h.id,
        "push 금지. 머지는 관리자가 한다",
        json!({}),
    )
    .await;
    let up_msg = say(
        &read,
        &up,
        None,
        &h.id,
        "이 일을 맡겨. 공개 저장소에 경로 금지",
        json!({}),
    )
    .await;
    say(
        &read,
        &pubc,
        Some(&root),
        &a.id,
        "위임",
        json!({ "kind": "delegation", "laneOrigin": { "messageId": up_msg } }),
    )
    .await;
    let solo_msg = say(&read, &solo, None, &h.id, "비밀 계획", json!({})).await;
    say(
        &read,
        &pubc,
        Some(&root),
        &a.id,
        "위임2",
        json!({ "laneOrigin": { "messageId": solo_msg } }),
    )
    .await;
    let stray = say(&read, &pubc, None, &h.id, "다른 스레드 말", json!({})).await;
    let agent_msg = say(&read, &pubc, Some(&root), &a.id, "에이전트 말", json!({})).await;
    sqlx::query(
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
    )
    .bind(&root)
    .bind(&pubc)
    .bind(json!({ "steps": [ { "id": "s1", "title": "t", "state": "active" } ] }).to_string())
    .execute(&read)
    .await
    .unwrap();

    let call = |who: &Account, args: Value| {
        let (read, w, who) = (read.clone(), w.clone(), who.clone());
        async move {
            inner(
                &answer(&read, Some(&w), &who, &args, &Side::Off)
                    .await
                    .unwrap(),
            )
        }
    };
    let add = |src: &str, extra: Value| {
        let mut a = json!({ "kind": "directive", "sourceMessageId": src, "label": "라벨" });
        for (k, v) in extra.as_object().unwrap() {
            a[k] = v.clone();
        }
        json!({ "threadRootId": root, "add": a })
    };
    let code = |v: &Value| v["error"]["code"].as_str().unwrap_or("").to_owned();

    // 거절.
    assert_eq!(
        code(&call(&a, add(&stray, json!({}))).await),
        "source_outside"
    );
    assert_eq!(
        code(&call(&a, add(&agent_msg, json!({}))).await),
        "invalid_source"
    );
    assert_eq!(
        code(&call(&a, add(&solo_msg, json!({}))).await),
        "source_forbidden"
    );
    assert_eq!(
        code(&call(&a, add(&m1, json!({ "span": { "start": 0, "end": 999 } }))).await),
        "bad_span"
    );
    // C2 — 옮긴 글자가 원문에 없으면 줄을 쓰지 않는다.
    assert_eq!(
        code(&call(&a, add(&m1, json!({ "quote": "원문에 없는 글자 zzqx" }))).await),
        "quote_not_found"
    );
    assert_eq!(
        code(&call(&a, add(&m1, json!({ "stepId": "s9" }))).await),
        "unknown_step"
    );

    // 이 스레드 글 · 구간.
    let first = call(&a, add(&m1, json!({ "span": { "start": 0, "end": 7 } }))).await;
    assert_eq!(first["ok"], true, "{first}");
    let first_id = first["id"].as_str().unwrap().to_owned();
    // 위쪽 사슬 글(전체).
    let upper = call(&a, add(&up_msg, json!({ "kind": "decision" }))).await;
    assert_eq!(upper["ok"], true, "{upper}");
    // 단계 범위.
    let scoped = call(&a, add(&m1, json!({ "kind": "scope", "stepId": "s1" }))).await;
    assert_eq!(scoped["ok"], true, "{scoped}");

    let r = call(&a, json!({ "threadRootId": root })).await;
    let ds = r["decisions"].as_array().unwrap();
    assert_eq!(ds.len(), 3, "{r}");
    assert_eq!(ds[0]["text"], "push 금지");
    assert_eq!(ds[1]["text"], "이 일을 맡겨. 공개 저장소에 경로 금지");

    // 위쪽 채널을 못 보는 b 에게는 그 구간을 가린다.
    let rb = call(&b, json!({ "threadRootId": root })).await;
    let d1 = &rb["decisions"].as_array().unwrap()[1];
    assert_eq!(d1["hidden"], true, "{rb}");
    assert_eq!(d1["text"], Value::Null);

    // 뒤집기.
    let next = call(
        &a,
        add(
            &m1,
            json!({ "span": { "start": 9, "end": 18 }, "supersedes": [first_id] }),
        ),
    )
    .await;
    assert_eq!(next["ok"], true, "{next}");
    assert_eq!(
        code(&call(&a, add(&m1, json!({ "supersedes": [first_id] }))).await),
        "already_superseded"
    );
    assert_eq!(
        code(&call(&a, add(&m1, json!({ "supersedes": [m1] }))).await),
        "unknown_supersedes"
    );

    // 단계가 끝나면 그 범위 줄이 빠진다.
    sqlx::query("update thread_plan set doc = $2::jsonb where root_id = $1::uuid")
        .bind(&root)
        .bind(json!({ "steps": [ { "id": "s1", "title": "t", "state": "done" } ] }).to_string())
        .execute(&read)
        .await
        .unwrap();
    let r = call(&a, json!({ "threadRootId": root })).await;
    let ids: Vec<&str> = r["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids.len(), 2, "{r}");
    assert!(!ids.contains(&first_id.as_str()));
    assert_eq!(
        r["omitted"],
        json!({ "superseded": 1, "stepDone": 1, "sourceDeleted": 0, "answered": 0 })
    );
    let all = call(
        &a,
        json!({ "threadRootId": root, "includeSuperseded": true }),
    )
    .await;
    assert_eq!(all["decisions"].as_array().unwrap().len(), 4, "{all}");

    // 사람 계정은 이 도구를 쓰지 않는다.
    assert_eq!(
        code(&call(&h, json!({ "threadRootId": root })).await),
        "agents_only"
    );
}

/// EC10b — 사람이 답한 카드도 근거로 받는다. 원문은 고른 답 이름표(+ 덧붙인 답), 말한 이는 답한 사람.
/// 에이전트가 답한 카드·안 답한 카드·권한 카드·다른 스레드 카드는 받지 않는다. 사람 글이 `meta.ask` 를 실어도 카드로 읽지 않는다.
#[tokio::test]
async fn ledger_accepts_human_answered_cards_only() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let read = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => read.clone(),
    };
    let h = mk(&read, "ec10b_h", "human").await;
    let h2 = mk(&read, "ec10b_h2", "human").await;
    let a = mk(&read, "ec10b_a", "agent").await;
    let b = mk(&read, "ec10b_b", "agent").await;
    let pubc = channel(&read, "ec10b-pub", false, &[]).await;
    let root = say(&read, &pubc, None, &h.id, "root", json!({})).await;
    let other_root = say(&read, &pubc, None, &h.id, "다른 스레드", json!({})).await;
    let options = json!([{ "id": "a", "label": "1~3 추천대로" }, { "id": "b", "label": "보류" }]);
    let card = |by: &str, extra: Value| {
        let mut ask = json!({ "options": options, "answeredWith": "a", "answeredBy": by });
        for (k, v) in extra.as_object().unwrap() {
            ask[k] = v.clone();
        }
        json!({ "kind": "ask", "ask": ask })
    };
    let picked = say(
        &read,
        &pubc,
        Some(&root),
        &a.id,
        "물음: 어느 안?",
        card(&h.id, json!({})),
    )
    .await;
    let typed = say(
        &read,
        &pubc,
        Some(&root),
        &a.id,
        "물음: 어느 안?",
        card(&h.id, json!({ "answeredText": "N0부터" })),
    )
    .await;
    let by_agent = say(
        &read,
        &pubc,
        Some(&root),
        &a.id,
        "물음",
        card(&b.id, json!({})),
    )
    .await;
    let open = say(
        &read,
        &pubc,
        Some(&root),
        &a.id,
        "물음",
        json!({ "kind": "ask", "ask": { "options": options } }),
    )
    .await;
    let mut perm_meta = card(&h.id, json!({}));
    perm_meta["permissionRequest"] = json!({ "kind": "tool" });
    let perm = say(&read, &pubc, Some(&root), &a.id, "권한", perm_meta).await;
    // 결정이 TS 길로 가는 다른 표지(권한 거울·머지 거절·사슬 백스톱)도 근거가 아니다.
    let mut ts_only = Vec::new();
    for k in ["permissionMirror", "mergeDenial", "chainBackstop"] {
        let mut m = card(&h.id, json!({}));
        m[k] = json!({ "kind": "x" });
        ts_only.push(say(&read, &pubc, Some(&root), &a.id, "권한류", m).await);
    }
    // 거울 카드: 원본이 다른 스레드에 있어도 거울은 이 스레드 — 근거로 받지 않는다(원본 카드를 쓴다).
    let mirror = say(
        &read,
        &pubc,
        Some(&root),
        &a.id,
        "물음(거울)",
        card(&h.id, json!({ "mirrorOf": other_root })),
    )
    .await;
    // 묶음 「추천대로 일괄」 답은 받되 「(일괄 답)」 표지를 붙인다.
    let bundled = say(
        &read,
        &pubc,
        Some(&root),
        &a.id,
        "물음(묶음)",
        card(&h.id, json!({ "answeredVia": "bundle" })),
    )
    .await;
    let elsewhere = say(
        &read,
        &pubc,
        Some(&other_root),
        &a.id,
        "물음",
        card(&h.id, json!({})),
    )
    .await;
    // 사람 글이 카드 꼴 meta 를 실어도 말한 이는 그 사람 · 원문은 본문이다.
    let human_fake = say(
        &read,
        &pubc,
        Some(&root),
        &h.id,
        "사람 본문",
        card(&h2.id, json!({})),
    )
    .await;

    let call = |who: &Account, args: Value| {
        let (read, w, who) = (read.clone(), w.clone(), who.clone());
        async move {
            inner(
                &answer(&read, Some(&w), &who, &args, &Side::Off)
                    .await
                    .unwrap(),
            )
        }
    };
    let add = |src: &str| json!({ "threadRootId": root, "add": { "kind": "decision", "sourceMessageId": src, "label": "카드 답" } });
    let code = |v: &Value| v["error"]["code"].as_str().unwrap_or("").to_owned();

    assert_eq!(code(&call(&a, add(&by_agent)).await), "invalid_source");
    assert_eq!(code(&call(&a, add(&open)).await), "invalid_source");
    assert_eq!(code(&call(&a, add(&perm)).await), "invalid_source");
    for src in &ts_only {
        assert_eq!(code(&call(&a, add(src)).await), "invalid_source", "{src}");
    }
    assert_eq!(code(&call(&a, add(&mirror)).await), "invalid_source");
    assert_eq!(code(&call(&a, add(&elsewhere)).await), "source_outside");

    for src in [&picked, &typed, &human_fake, &bundled] {
        let r = call(&a, add(src)).await;
        assert_eq!(r["ok"], true, "{r}");
    }
    let r = call(&b, json!({ "threadRootId": root })).await;
    let ds = r["decisions"].as_array().unwrap();
    assert_eq!(ds.len(), 4, "{r}");
    assert_eq!(ds[0]["text"], "1~3 추천대로");
    assert_eq!(ds[0]["sourceAuthorId"], h.id.as_str());
    assert_eq!(ds[0]["by"], a.id.as_str());
    assert_eq!(ds[1]["text"], "1~3 추천대로 — N0부터");
    assert_eq!(ds[2]["text"], "사람 본문");
    assert_eq!(ds[2]["sourceAuthorId"], h.id.as_str());
    assert_eq!(ds[3]["text"], "1~3 추천대로 (일괄 답)");
}

/// EC11a — 앱 라우트 `GET /threads/{rootId}/decisions` 는 MCP 읽기와 같은 답을 사람 계정에도 준다.
/// uuid 아님·루트 아님·채널 못 봄은 404, `includeSuperseded` 는 `1`·`true` 만 참.
#[tokio::test]
async fn decisions_route_reads_for_viewers_only() {
    use axum::extract::{Path, RawQuery, State};
    use axum::http::StatusCode;
    use harkroom_server::auth::{Auth, RequireAccount};
    use harkroom_server::core::thread_plan_read::get_thread_decisions;
    use std::sync::Arc;

    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let read = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => read.clone(),
    };
    let h = mk(&read, "ec11_h", "human").await;
    let a = mk(&read, "ec11_a", "agent").await;
    let out = mk(&read, "ec11_out", "human").await;
    let ch = channel(&read, "ec11-priv", true, &[&h.id, &a.id]).await;
    let root = say(&read, &ch, None, &h.id, "root", json!({})).await;
    let m1 = say(
        &read,
        &ch,
        Some(&root),
        &h.id,
        "push 금지. 머지는 관리자가 한다",
        json!({}),
    )
    .await;
    let add = |span: Value, extra: Value| {
        let mut d =
            json!({ "kind": "directive", "sourceMessageId": m1, "label": "라벨", "span": span });
        for (k, v) in extra.as_object().unwrap() {
            d[k] = v.clone();
        }
        json!({ "threadRootId": root, "add": d })
    };
    let first = inner(
        &answer(
            &read,
            Some(&w),
            &a,
            &add(json!({ "start": 0, "end": 7 }), json!({})),
            &Side::Off,
        )
        .await
        .unwrap(),
    );
    assert_eq!(first["ok"], true, "{first}");
    let next = inner(
        &answer(
            &read,
            Some(&w),
            &a,
            &add(
                json!({ "start": 9, "end": 18 }),
                json!({ "supersedes": [first["id"]] }),
            ),
            &Side::Off,
        )
        .await
        .unwrap(),
    );
    assert_eq!(next["ok"], true, "{next}");

    let get = |who: &Account, root: &str, q: Option<&str>| {
        let (pool, who, root, q) = (
            read.clone(),
            who.clone(),
            root.to_owned(),
            q.map(str::to_owned),
        );
        async move {
            let res = get_thread_decisions(
                State(Arc::new(pool)),
                RequireAccount(who, Auth::default()),
                Path(root),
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

    // 사람이 읽는다 — 뒤집힌 줄은 기본에서 빠진다(MCP 읽기와 같은 꼴).
    let (st, v) = get(&h, &root, None).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let ds = v["decisions"].as_array().unwrap();
    assert_eq!(ds.len(), 1, "{v}");
    assert_eq!(ds[0]["text"], "머지는 관리자가 ");
    assert_eq!(v["omitted"]["superseded"], 1, "{v}");
    let mcp = inner(
        &answer(
            &read,
            Some(&w),
            &a,
            &json!({ "threadRootId": root }),
            &Side::Off,
        )
        .await
        .unwrap(),
    );
    assert_eq!(v["decisions"], mcp["decisions"]);

    // includeSuperseded 는 1·true 만.
    let (_, all) = get(&h, &root, Some("includeSuperseded=1")).await;
    assert_eq!(all["decisions"].as_array().unwrap().len(), 2, "{all}");
    let (_, t) = get(&h, &root, Some("includeSuperseded=true")).await;
    assert_eq!(t["decisions"].as_array().unwrap().len(), 2, "{t}");
    let (_, zero) = get(&h, &root, Some("includeSuperseded=0")).await;
    assert_eq!(zero["decisions"].as_array().unwrap().len(), 1, "{zero}");

    // 채널을 못 보는 계정 · 루트 아님 · uuid 아님 → 404.
    assert_eq!(get(&out, &root, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&h, &m1, None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&h, "not-a-uuid", None).await.0, StatusCode::NOT_FOUND);
}

/// s119 P1 — 같은 근거 글·같은 종류에 구간이 겹치는 살아 있는 줄이 있으면 새 줄을 넣지 않고 그 줄 id 를 `duplicate: true` 로 돌려준다.
/// 종류가 다르거나 구간이 겹치지 않으면(반열린 구간이라 맞닿기만 한 것 포함) 새 줄이다. 뒤집힌 줄·이번에 뒤집는 줄은 중복으로 보지 않는다.
#[tokio::test]
async fn ledger_returns_existing_row_for_duplicate() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let read = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => read.clone(),
    };
    let h = mk(&read, "p1dup_h", "human").await;
    let a = mk(&read, "p1dup_a", "agent").await;
    let b = mk(&read, "p1dup_b", "agent").await;
    let ch = channel(&read, "p1dup-pub", false, &[]).await;
    let root = say(&read, &ch, None, &h.id, "root", json!({})).await;
    let m1 = say(
        &read,
        &ch,
        Some(&root),
        &h.id,
        "push 금지. 머지는 관리자가 한다",
        json!({}),
    )
    .await;
    let m2 = say(&read, &ch, Some(&root), &h.id, "다른 글", json!({})).await;

    let call = |who: &Account, args: Value| {
        let (read, w, who) = (read.clone(), w.clone(), who.clone());
        async move {
            inner(
                &answer(&read, Some(&w), &who, &args, &Side::Off)
                    .await
                    .unwrap(),
            )
        }
    };
    let add = |src: &str, kind: &str, span: (u32, u32), extra: Value| {
        let mut a = json!({ "kind": kind, "sourceMessageId": src, "label": "라벨",
            "span": { "start": span.0, "end": span.1 } });
        for (k, v) in extra.as_object().unwrap() {
            a[k] = v.clone();
        }
        json!({ "threadRootId": root, "add": a })
    };
    let count = || async {
        sqlx::query_scalar::<_, i64>(
            "select count(*)::int8 from thread_decision where thread_root_id = $1::uuid",
        )
        .bind(&root)
        .fetch_one(&read)
        .await
        .unwrap()
    };

    let first = call(&a, add(&m1, "directive", (0, 7), json!({}))).await;
    assert_eq!(first["ok"], true, "{first}");
    assert!(first.get("duplicate").is_none(), "{first}");
    let first_id = first["id"].as_str().unwrap().to_owned();

    // 다른 에이전트가 겹치게 다시 자름 → 있던 줄.
    let again = call(&b, add(&m1, "directive", (2, 12), json!({}))).await;
    assert_eq!(again["ok"], true, "{again}");
    assert_eq!(again["duplicate"], true, "{again}");
    assert_eq!(again["id"], first_id.as_str());
    assert_eq!(again["superseded"], json!([]));
    assert_eq!(count().await, 1);

    // 종류가 다름 · 맞닿기만 함 · 다른 근거 글 → 새 줄.
    for args in [
        add(&m1, "scope", (0, 7), json!({})),
        add(&m1, "directive", (7, 12), json!({})),
        add(&m2, "directive", (0, 2), json!({})),
    ] {
        let r = call(&a, args).await;
        assert_eq!(r["ok"], true, "{r}");
        assert!(r.get("duplicate").is_none(), "{r}");
    }
    assert_eq!(count().await, 4);

    // 이번에 뒤집는 줄은 중복으로 보지 않는다(같은 구간 다시 자르기).
    let next = call(
        &a,
        add(
            &m1,
            "directive",
            (0, 7),
            json!({ "supersedes": [first_id] }),
        ),
    )
    .await;
    assert_eq!(next["ok"], true, "{next}");
    assert!(next.get("duplicate").is_none(), "{next}");
    assert_ne!(next["id"], first_id.as_str());
    // 뒤집힌 줄은 살아 있지 않다 — 이제 중복 상대는 새 줄이다.
    let dup = call(&b, add(&m1, "directive", (1, 3), json!({}))).await;
    assert_eq!(dup["duplicate"], true, "{dup}");
    assert_eq!(dup["id"], next["id"]);
    assert_eq!(count().await, 5);
}

/// C3 — 한 번짜리(`until: answered`) 줄은 근거 글 뒤에 **그 줄을 올린 에이전트**의 완료 보고가 이 스레드에 서면 읽기에서 빠진다.
/// 다른 에이전트의 보고·근거 글보다 앞선 보고·다른 스레드의 보고·보고가 아닌 답은 닫지 않는다. standing 줄은 보고가 서도 남는다.
#[tokio::test]
async fn ledger_drops_answered_lines_once_the_raiser_reports() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let read = PgPool::connect(&url).await.unwrap();
    let w = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => read.clone(),
    };
    let h = mk(&read, "c3_h", "human").await;
    let a = mk(&read, "c3_a", "agent").await;
    let b = mk(&read, "c3_b", "agent").await;
    let ch = channel(&read, "c3-pub", false, &[]).await;
    let root = say(&read, &ch, None, &h.id, "root", json!({})).await;
    let report = json!({ "kind": "report", "report": { "checks": ["c"] } });
    // 근거 글보다 앞선 a 의 보고 — 답이 아니다.
    say(&read, &ch, Some(&root), &a.id, "앞선 보고", report.clone()).await;
    let once = say(
        &read,
        &ch,
        Some(&root),
        &h.id,
        "그림으로 그려 줘",
        json!({}),
    )
    .await;
    let keep = say(&read, &ch, Some(&root), &h.id, "push 는 하지 마", json!({})).await;

    let call = |who: &Account, args: Value| {
        let (read, w, who) = (read.clone(), w.clone(), who.clone());
        async move {
            inner(
                &answer(&read, Some(&w), &who, &args, &Side::Off)
                    .await
                    .unwrap(),
            )
        }
    };
    let add = |src: &str, until: Option<&str>| {
        let mut a = json!({ "kind": "directive", "sourceMessageId": src, "label": "라벨" });
        if let Some(u) = until {
            a["until"] = json!(u);
        }
        json!({ "threadRootId": root, "add": a })
    };
    let one_off = call(&a, add(&once, Some("answered"))).await;
    assert_eq!(one_off["ok"], true, "{one_off}");
    let standing = call(&a, add(&keep, None)).await;
    assert_eq!(standing["ok"], true, "{standing}");
    let ids = |v: &Value| -> Vec<String> {
        v["decisions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| d["id"].as_str().unwrap().to_owned())
            .collect()
    };

    // 닫지 않는 것들: 다른 에이전트의 보고 · a 의 보통 답 · 다른 스레드에 선 a 의 보고.
    say(&read, &ch, Some(&root), &b.id, "b 보고", report.clone()).await;
    say(&read, &ch, Some(&root), &a.id, "보통 답", json!({})).await;
    say(&read, &ch, None, &a.id, "다른 스레드 보고", report.clone()).await;
    let r = call(&a, json!({ "threadRootId": root })).await;
    assert_eq!(ids(&r).len(), 2, "{r}");
    assert_eq!(r["decisions"][0]["until"], "answered", "{r}");
    assert_eq!(r["omitted"]["answered"], 0, "{r}");

    // a 의 완료 보고가 서면 한 번짜리 줄만 빠진다.
    let done = say(&read, &ch, Some(&root), &a.id, "끝", report.clone()).await;
    let r = call(&a, json!({ "threadRootId": root })).await;
    assert_eq!(ids(&r), [standing["id"].as_str().unwrap()], "{r}");
    assert_eq!(r["omitted"]["answered"], 1, "{r}");
    let all = call(
        &a,
        json!({ "threadRootId": root, "includeSuperseded": true }),
    )
    .await;
    assert_eq!(ids(&all).len(), 2, "{all}");
    assert_eq!(all["decisions"][0]["answered"], true, "{all}");

    // 보고 글이 지워지면 줄은 다시 보인다(행을 고치지 않고 읽을 때 판정한다).
    sqlx::query("update message set deleted_at = now() where id = $1::uuid")
        .bind(&done)
        .execute(&read)
        .await
        .unwrap();
    let r = call(&a, json!({ "threadRootId": root })).await;
    assert_eq!(ids(&r).len(), 2, "{r}");
}
