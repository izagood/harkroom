//! 「또 적음」 지표(`loops::memory_embed` 의 새 기억 최고 유사도·같은 slug 문장 재추가)와 마이그레이션 228 을 실제 Postgres
//! (pgvector)로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다). 쓰는 쪽은
//! `HARKROOM_TEST_WRITE_DATABASE_URL`(있으면) 역할 = 조각 권한 + 검수 표 권한(+ 읽기 전부).
use harkroom_server::embed::{EmbedConfig, Embedder};
use harkroom_server::loops::memory_embed::{
    MEMORY_EMBED_PRIVILEGES, REDUP_REVISION_PRIVILEGES, REDUP_TABLE_PRIVILEGES,
    REDUP_TABLE_SEQUENCES, Redup, fill, fill_with,
};
use sqlx::PgPool;
use std::collections::HashSet;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 글에 「사과」가 들면 [1,0,0], 「바나나」면 [0,1,0], 아니면 [0,0,1] 을 주는 가짜 임베딩 서비스.
async fn fake() -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let mut buf = vec![];
            let mut chunk = [0u8; 8192];
            let body = loop {
                let n = s.read(&mut chunk).await.unwrap_or(0);
                buf.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&buf).into_owned();
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let want: usize = head
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length: ")?
                                .parse()
                                .ok()
                        })
                        .unwrap_or(0);
                    if rest.len() >= want {
                        break rest.to_owned();
                    }
                }
                if n == 0 {
                    break String::new();
                }
            };
            let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let inputs = v["input"].as_array().cloned().unwrap_or_default();
            let data: Vec<_> = inputs
                .iter()
                .enumerate()
                .map(|(i, t)| {
                    let t = t.as_str().unwrap_or("");
                    let e = if t.contains("사과") {
                        [1.0, 0.0, 0.0]
                    } else if t.contains("바나나") {
                        [0.0, 1.0, 0.0]
                    } else {
                        [0.0, 0.0, 1.0]
                    };
                    serde_json::json!({ "index": i, "embedding": e })
                })
                .collect();
            let out = serde_json::json!({ "data": data }).to_string();
            let res = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                out.len()
            );
            s.write_all(res.as_bytes()).await.ok();
            s.shutdown().await.ok();
        }
    });
    base
}

async fn account(admin: &PgPool, handle: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
    )
    .bind(handle)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// `age_days` 일 전에 만든 기억.
async fn put(admin: &PgPool, account: &str, slug: &str, value: &str, age_days: i32) {
    sqlx::query(
        "insert into agent_memory (account_id, slug, value, created_at, updated_at) \
         values ($1::uuid, $2, $3, now() - make_interval(days => $4), now())",
    )
    .bind(account)
    .bind(slug)
    .bind(value)
    .bind(age_days)
    .execute(admin)
    .await
    .unwrap();
}

/// `memory.set` 이 고쳐 쓸 때처럼 앞 판을 남기고 본문을 바꾼다.
async fn rewrite(admin: &PgPool, account: &str, slug: &str, value: &str, reason: Option<&str>) {
    sqlx::query(
        "insert into agent_memory_revision (account_id, slug, value, description, updated_at, reason, kind) \
         select account_id, slug, value, description, updated_at, $3, kind from agent_memory \
         where account_id = $1::uuid and slug = $2",
    )
    .bind(account)
    .bind(slug)
    .bind(reason)
    .execute(admin)
    .await
    .unwrap();
    sqlx::query(
        "update agent_memory set value = $3, updated_at = now() where account_id = $1::uuid and slug = $2",
    )
    .bind(account)
    .bind(slug)
    .bind(value)
    .execute(admin)
    .await
    .unwrap();
}

/// `(slug, nearest_slug, similarity)` — 한 계정.
async fn rows(admin: &PgPool, account: &str) -> Vec<(String, Option<String>, Option<f32>)> {
    sqlx::query_as(
        "select slug, nearest_slug, similarity from memory_new_nearest where account_id = $1::uuid order by slug",
    )
    .bind(account)
    .fetch_all(admin)
    .await
    .unwrap()
}

fn metric(name: &str) -> f64 {
    let mut out = String::new();
    harkroom_server::memory_redup_metrics::render(&mut out);
    out.lines()
        .find(|l| l.starts_with(name))
        .and_then(|l| l.rsplit(' ').next()?.parse().ok())
        .unwrap_or_else(|| panic!("{name}"))
}

#[tokio::test]
async fn new_memory_nearest_and_rewrite_repeats() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let write_url =
        std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").unwrap_or_else(|_| url.clone());
    let admin = PgPool::connect(&url).await.unwrap();
    let w = PgPool::connect(&write_url).await.unwrap();
    for (t, s) in [
        (MEMORY_EMBED_PRIVILEGES, &[][..]),
        (REDUP_TABLE_PRIVILEGES, REDUP_TABLE_SEQUENCES),
        (REDUP_REVISION_PRIVILEGES, &[][..]),
    ] {
        let missing = harkroom_server::write::missing_in(&w, t, s).await.unwrap();
        assert!(missing.is_empty(), "write role lacks {missing:?}");
    }
    let on = Redup {
        table: true,
        rewrites: true,
    };
    let e = Embedder::new(EmbedConfig {
        base: fake().await,
        model: "m1".into(),
        dim: 3,
    });
    let a = account(&admin, "redup-a").await;
    let b = account(&admin, "redup-b").await;
    let c = account(&admin, "redup-c").await;

    // 1) 백필 — 오래된 기억은 「새 기억」이 아니다. core·보관·다른 계정은 뒤에서 견주는 쪽으로도 안 든다.
    put(&admin, &a, "core", "사과", 30).await;
    put(&admin, &a, "mem/a-old", "사과\n- 머지는 래퍼로만 한다", 30).await;
    put(&admin, &a, "mem/a-arch", "사과", 30).await;
    put(&admin, &b, "mem/b-apple", "사과", 30).await;
    let got = fill_with(&w, &e, &mut HashSet::new(), on).await.unwrap();
    assert_eq!(
        (got.docs, got.new_measured, got.rewrites_measured),
        (3, 0, 0)
    );
    sqlx::query("update agent_memory set archived_at = now() where slug = 'mem/a-arch'")
        .execute(&admin)
        .await
        .unwrap();

    // 2) 새 기억 둘 — 가장 가까운 것은 같은 계정의 보관 안 된 기존 기억이다(보관한 a-arch 가 이름순으로 앞서도 빠진다).
    put(&admin, &a, "mem/a-new", "사과 또", 0).await;
    put(&admin, &a, "mem/a-banana", "바나나", 0).await;
    // 견줄 것이 없는 계정.
    put(&admin, &c, "mem/c-only", "사과", 0).await;
    let got = fill_with(&w, &e, &mut HashSet::new(), on).await.unwrap();
    assert_eq!((got.docs, got.new_measured), (3, 3));
    let r = rows(&admin, &a).await;
    assert_eq!(r.len(), 2, "{r:?}");
    let banana = &r[0];
    assert_eq!(banana.0, "mem/a-banana");
    assert!(banana.2.unwrap() < 0.01, "{banana:?}");
    let apple = &r[1];
    assert_eq!(apple.0, "mem/a-new");
    assert_eq!(apple.1.as_deref(), Some("mem/a-old"));
    assert!(apple.2.unwrap() > 0.99, "{apple:?}");
    for (_, n, _) in &r {
        assert!(
            !matches!(n.as_deref(), Some("core" | "mem/a-arch" | "mem/b-apple")),
            "{n:?}"
        );
    }
    assert_eq!(rows(&admin, &c).await, [("mem/c-only".into(), None, None)]);
    assert!(rows(&admin, &b).await.is_empty(), "백필은 표에 안 든다");

    // 3) 고쳐 쓰기 — 앞 판에 있던 문장을 다시 붙인 수를 센다. 병합이 낀 고쳐 쓰기는 세지 않는다. 새 기억으로도 안 센다.
    let sum = "harkroom_memory_rewrite_repeated_sentences_sum";
    let before = metric(sum);
    rewrite(
        &admin,
        &a,
        "mem/a-old",
        "사과\n- 머지는 래퍼로만 한다\n- 새로 알게 된 사실이 있다\n* 머지는  래퍼로만 한다.",
        None,
    )
    .await;
    rewrite(&admin, &a, "mem/a-banana", "바나나\n바나나", Some("merge")).await;
    let got = fill_with(&w, &e, &mut HashSet::new(), on).await.unwrap();
    assert_eq!(
        (got.docs, got.new_measured, got.rewrites_measured),
        (2, 0, 1)
    );
    assert_eq!(metric(sum) - before, 1.0);

    // 4) 판 표 권한이 없다고 보면(기본) 고쳐 쓰기는 세지 않고, 표 권한이 없으면 표에 쓰지 않는다 — 히스토그램은 남는다.
    rewrite(
        &admin,
        &a,
        "mem/a-old",
        "사과\n- 머지는 래퍼로만 한다",
        None,
    )
    .await;
    put(&admin, &a, "mem/a-later", "사과 또또", 0).await;
    let got = fill(&w, &e, &mut HashSet::new()).await.unwrap();
    assert_eq!(
        (got.docs, got.new_measured, got.rewrites_measured),
        (2, 1, 0)
    );
    assert_eq!(rows(&admin, &a).await.len(), 2, "표에 안 쓴다");

    // 5) 새 기억이 지워지면 검수 줄도 지워진다.
    sqlx::query("delete from agent_memory where slug = 'mem/a-new'")
        .execute(&admin)
        .await
        .unwrap();
    assert_eq!(rows(&admin, &a).await.len(), 1);
}
