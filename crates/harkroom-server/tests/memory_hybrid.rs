//! 기억 하이브리드 검색(`core::mem_hybrid` + `mem_recall::search_with`)을 실제 Postgres(pgvector)로 본다 — 꺼짐이면 낱말과 같고,
//! 켜짐이면 다른 말로 쓴 기억이 잡히고, 임베딩이 실패·지연이면 낱말 답 그대로, 기준값 밑은 빠진다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::mem_recall::{extra_rows, search_with};
use harkroom_server::core::mem_hybrid::Hybrid;
use harkroom_server::embed::{EmbedConfig, Embedder};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const DIM: usize = 4;

/// 가짜 임베딩 — 글에 `배포` 가 들면 [1,0,0,0], `날씨` 면 [0,1,0,0], 그 밖은 [0,0,1,0]. `BOOM` 은 500, `SLOW` 는 2초 뒤 답.
async fn fake() -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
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
                if body.contains("SLOW") {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                let v: Value = serde_json::from_str(&body).unwrap_or_default();
                let inputs: Vec<String> = v["input"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let status = if body.contains("BOOM") {
                    "500 Internal Server Error"
                } else {
                    "200 OK"
                };
                let data: Vec<_> = inputs
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let e = if t.contains("배포") {
                            [1.0, 0.0, 0.0, 0.0]
                        } else if t.contains("날씨") {
                            [0.0, 1.0, 0.0, 0.0]
                        } else {
                            [0.0, 0.0, 1.0, 0.0]
                        };
                        json!({ "index": i, "embedding": e })
                    })
                    .collect();
                let out = json!({ "data": data }).to_string();
                let res = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{out}",
                    out.len()
                );
                s.write_all(res.as_bytes()).await.ok();
                s.shutdown().await.ok();
            });
        }
    });
    base
}

async fn hybrid(base: &str, min_sim: f64, ready: bool) -> Hybrid {
    let e = Arc::new(Embedder::new(EmbedConfig {
        base: base.to_owned(),
        model: "t".into(),
        dim: DIM,
    }));
    if ready {
        assert!(e.check_health().await);
    }
    Hybrid {
        embedder: e,
        min_sim,
        search_min_sim: min_sim,
    }
}

async fn agent(pool: &PgPool, handle: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
    )
    .bind(handle)
    .fetch_one(pool)
    .await
    .unwrap();
    Account {
        id,
        handle: handle.into(),
        display_name: handle.into(),
        kind: "agent".into(),
        is_admin: false,
        role: "member".into(),
        status: "online".into(),
        status_text: None,
        avatar_attachment_id: None,
    }
}

/// 기억 하나 + body 조각 하나(벡터를 직접 준다).
async fn put(pool: &PgPool, me: &Account, slug: &str, desc: &str, vec: &str) {
    sqlx::query(
        "insert into agent_memory (account_id, slug, value, description, kind) values ($1::uuid, $2, $3, $4, 'topic')",
    )
    .bind(&me.id)
    .bind(slug)
    .bind(format!("{desc} 본문"))
    .bind(desc)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "insert into agent_memory_chunk (account_id, slug, source, idx, start_char, len_char, doc_hash, model, dim, embedding) \
         values ($1::uuid, $2, 'body', 0, 0, 1, 'h', 't', $3, $4::vector)",
    )
    .bind(&me.id)
    .bind(slug)
    .bind(DIM as i32)
    .bind(vec)
    .execute(pool)
    .await
    .unwrap();
}

async fn search(pool: &PgPool, me: &Account, args: Value, h: Option<&Hybrid>) -> String {
    search_with(pool, pool, me, &args, h).await.unwrap()
}

fn hits(raw: &str) -> Vec<Value> {
    let t: Value = serde_json::from_str(raw).unwrap();
    let inner: Value = serde_json::from_str(t["content"][0]["text"].as_str().unwrap()).unwrap();
    inner["hits"].as_array().unwrap().clone()
}

fn slugs(raw: &str) -> Vec<String> {
    hits(raw)
        .iter()
        .map(|h| h["slug"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn hybrid_mixes_falls_back_and_cuts() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = agent(&pool, "hyb-a").await;
    // 낱말로 잡히는 것 · 다른 말로 쓴 것(벡터 1.0) · 엉뚱한 것(벡터 0) · 반쯤 가까운 것(벡터 0.4)
    put(&pool, &me, "mem/deploy-log", "배포 버전 기록", "[0,0,1,0]").await;
    put(
        &pool,
        &me,
        "mem/release/bump",
        "서버 판올림 절차",
        "[1,0,0,0]",
    )
    .await;
    put(&pool, &me, "mem/weather", "날씨 메모", "[0,1,0,0]").await;
    put(
        &pool,
        &me,
        "mem/near",
        "반쯤 닮은 메모",
        "[0.4,0.9165151,0,0]",
    )
    .await;
    // 다른 계정의 조각은 안 섞인다.
    let other = agent(&pool, "hyb-b").await;
    put(
        &pool,
        &other,
        "mem/release/other",
        "남의 판올림",
        "[1,0,0,0]",
    )
    .await;

    let base = fake().await;
    let on = hybrid(&base, 0.5, true).await;
    let plain = json!({ "query": "배포 버전 올리기", "limit": 5 });

    // 1) 꺼짐 = 지금의 낱말 검색.
    let off = search(&pool, &me, plain.clone(), None).await;
    assert_eq!(slugs(&off), ["mem/deploy-log"]);
    assert!(!off.contains("similarity"));

    // 2) 켜짐 + 정상 — 다른 말로 쓴 기억이 잡히고, 기준값 밑(0, 0.4)과 남의 것은 빠진다.
    let got = search(&pool, &me, plain.clone(), Some(&on)).await;
    let mut s = slugs(&got);
    s.sort();
    assert_eq!(s, ["mem/deploy-log", "mem/release/bump"], "{got}");
    let bump = hits(&got)
        .into_iter()
        .find(|h| h["slug"] == "mem/release/bump")
        .unwrap();
    assert_eq!(bump["score"], 0);
    assert_eq!(bump["similarity"], 1.0);

    // 3) 기준값을 낮추면 0.4 짜리가 들어온다(0 짜리는 그래도 빠진다).
    let low = hybrid(&base, 0.3, true).await;
    let got = search(&pool, &me, plain.clone(), Some(&low)).await;
    assert!(slugs(&got).contains(&"mem/near".to_owned()), "{got}");
    assert!(!slugs(&got).contains(&"mem/weather".to_owned()), "{got}");

    // 4) 임베딩 실패·준비 전·지연이면 낱말 답과 글자까지 같다. 지연은 1.2초 시한에서 끊긴다.
    for q in ["배포 버전 BOOM", "배포 버전 SLOW"] {
        let args = json!({ "query": q, "limit": 5 });
        let want = search(&pool, &me, args.clone(), None).await;
        let t = Instant::now();
        assert_eq!(
            search(&pool, &me, args.clone(), Some(&on)).await,
            want,
            "{q}"
        );
        assert!(
            t.elapsed() < Duration::from_millis(1900),
            "{q} {:?}",
            t.elapsed()
        );
    }
    let cold = hybrid(&base, 0.5, false).await;
    assert_eq!(search(&pool, &me, plain.clone(), Some(&cold)).await, off);

    // 5) recall — 벡터로만 잡힌 것은 nameHits·termHits 없이 similarity 를 싣는다. exclude 는 벡터 쪽에도 먹는다.
    let recall =
        json!({ "query": "배포 버전 올리기", "limit": 5, "recall": true, "includeValue": true });
    let word = search(&pool, &me, recall.clone(), None).await;
    assert_eq!(slugs(&word), ["mem/deploy-log"]);
    let got = search(&pool, &me, recall.clone(), Some(&on)).await;
    let h = hits(&got);
    let bump = h.iter().find(|h| h["slug"] == "mem/release/bump").unwrap();
    assert!(
        bump.get("nameHits").is_none() && bump.get("termHits").is_none(),
        "{got}"
    );
    assert_eq!(bump["value"], "서버 판올림 절차 본문");
    let log = h.iter().find(|h| h["slug"] == "mem/deploy-log").unwrap();
    assert_eq!(log["nameHits"], 2);
    let mut skip = recall.clone();
    skip["exclude"] = json!(["mem/release/bump"]);
    assert_eq!(
        slugs(&search(&pool, &me, skip, Some(&on)).await),
        ["mem/deploy-log"]
    );

    // 6) 후속 턴(focus)은 새 글의 뜻으로 찾는다 — focus 가 날씨면 판올림 기억은 안 온다.
    let mut f = recall.clone();
    f["query"] = json!("배포 버전 메모 날씨");
    f["focus"] = json!("날씨 메모");
    let got = search(&pool, &me, f, Some(&on)).await;
    assert!(
        !slugs(&got).contains(&"mem/release/bump".to_owned()),
        "{got}"
    );
    assert!(slugs(&got).contains(&"mem/weather".to_owned()), "{got}");

    // 7) 보관한 기억은 recall 벡터 쪽에서도 빠진다. 같은 DB 를 쓰는 옆 시험도 같은 slug 를 두므로 내 계정 것만 보관한다.
    sqlx::query("update agent_memory set archived_at = now() where account_id = $1::uuid and slug = 'mem/release/bump'")
        .bind(&me.id)
        .execute(&pool)
        .await
        .unwrap();
    let got = search(&pool, &me, recall, Some(&on)).await;
    assert!(
        !slugs(&got).contains(&"mem/release/bump".to_owned()),
        "{got}"
    );
}

/// 벡터로만 잡힌 slug 를 다시 읽는 조회는 낱말 쪽과 같은 범위다 — 벡터 조회 뒤에 숨김·보관 처리된 기억, `core`,
/// 남의 기억은 실리지 않고, 보관은 `includeArchived` 일 때만 실린다.
#[tokio::test]
async fn reread_of_vector_only_rows_keeps_scope() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = agent(&pool, "hyb-c").await;
    let other = agent(&pool, "hyb-d").await;
    for slug in ["mem/keep", "mem/flagged", "mem/archived"] {
        put(&pool, &me, slug, "아무 메모", "[1,0,0,0]").await;
    }
    put(&pool, &other, "mem/theirs", "남의 메모", "[1,0,0,0]").await;
    sqlx::query("insert into agent_memory (account_id, slug, value, kind) values ($1::uuid, 'core', 'c', 'topic')")
        .bind(&me.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("update agent_memory set flagged_at = now() where account_id = $1::uuid and slug = 'mem/flagged'")
        .bind(&me.id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("update agent_memory set archived_at = now() where account_id = $1::uuid and slug = 'mem/archived'")
        .bind(&me.id)
        .execute(&pool)
        .await
        .unwrap();
    let ask: Vec<String> = [
        "mem/keep",
        "mem/flagged",
        "mem/archived",
        "mem/theirs",
        "core",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    let got = |rows: Vec<harkroom_server::core::mcp::mem_recall::PlainHit>| {
        let mut v: Vec<String> = rows.into_iter().map(|h| h.slug).collect();
        v.sort();
        v
    };
    let plain = extra_rows(&pool, &me.id, &ask, false, false).await.unwrap();
    assert_eq!(got(plain), ["mem/keep"]);
    let with_archived = extra_rows(&pool, &me.id, &ask, true, true).await.unwrap();
    assert!(with_archived.iter().all(|h| h.value.is_some()));
    assert_eq!(got(with_archived), ["mem/archived", "mem/keep"]);
}

/// 지표는 프로세스 하나에 하나라 옆 시험의 질의도 센다 — 늘었는지만 본다.
#[tokio::test]
async fn query_embedding_is_counted() {
    let base = fake().await;
    let on = hybrid(&base, 0.5, true).await;
    let count = |word: &str| {
        let mut s = String::new();
        harkroom_server::embed_metrics::render(&mut s);
        s.lines()
            .find(|l| {
                l.starts_with("harkroom_embed_requests_total")
                    && l.contains("kind=\"query\"")
                    && l.contains(&format!("result=\"{word}\""))
            })
            .and_then(|l| l.rsplit(' ').next()?.parse::<u64>().ok())
            .unwrap()
    };
    let (ok, http, timeout) = (count("ok"), count("http_error"), count("timeout"));
    assert!(on.embedder.query("배포").await.is_some());
    assert!(on.embedder.query("BOOM").await.is_none());
    assert!(on.embedder.query("SLOW").await.is_none());
    assert!(count("ok") > ok, "ok");
    assert!(count("http_error") > http, "http_error");
    assert!(count("timeout") > timeout, "timeout");
}

/// `harkroom_memory_search_*` 한 줄의 지금 값(없으면 0).
fn metric(prefix: &str) -> f64 {
    let mut s = String::new();
    harkroom_server::memory_search_metrics::render(&mut s);
    s.lines()
        .find(|l| l.starts_with(prefix))
        .and_then(|l| l.rsplit(' ').next()?.parse::<f64>().ok())
        .unwrap_or_else(|| panic!("{prefix}"))
}

/// 하이브리드 지표 — 뜻으로만 잡힌 hit·유사도 칸·기준값 밑 최고·폴백 원인·처리 시간(on/off)을 센다. 지표는 프로세스에 하나라
/// 옆 시험의 검색도 세므로 늘어난 것이 「적어도」 맞는지만 본다. 꺼짐 답은 지표와 무관하게 그대로다.
#[tokio::test]
async fn hybrid_search_is_measured() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let me = agent(&pool, "hyb-m").await;
    put(&pool, &me, "mem/deploy-log", "배포 버전 기록", "[0,0,1,0]").await;
    put(
        &pool,
        &me,
        "mem/release/bump",
        "서버 판올림 절차",
        "[1,0,0,0]",
    )
    .await;
    // 질의 [1,0,0,0] 과의 코사인 0.4 — 기준값 0.5 밑으로 버려진다.
    put(
        &pool,
        &me,
        "mem/near",
        "반쯤 닮은 메모",
        "[0.4,0.9165151,0,0]",
    )
    .await;
    let base = fake().await;
    let on = hybrid(&base, 0.5, true).await;
    let args = json!({ "query": "배포 버전 올리기", "limit": 5 });

    let only = "harkroom_memory_search_vector_only_hits_bucket{mode=\"search\",le=\"+Inf\"}";
    let only_sum = "harkroom_memory_search_vector_only_hits_sum{mode=\"search\"}";
    let sim_10 = "harkroom_memory_search_similarity_bucket{mode=\"search\",le=\"+Inf\"}";
    let sim_09 = "harkroom_memory_search_similarity_bucket{mode=\"search\",le=\"0.9\"}";
    let below_45 =
        "harkroom_memory_search_best_below_min_similarity_bucket{mode=\"search\",le=\"0.45\"}";
    let on_n = "harkroom_memory_search_duration_seconds_count{mode=\"search\",hybrid=\"on\"}";
    let off_n = "harkroom_memory_search_duration_seconds_count{mode=\"search\",hybrid=\"off\"}";
    let snap = |ps: &[&str]| ps.iter().map(|p| metric(p)).collect::<Vec<_>>();
    let ps = [only, only_sum, sim_10, sim_09, below_45, on_n, off_n];
    let before = snap(&ps);

    let off = search(&pool, &me, args.clone(), None).await;
    assert!(!off.contains("similarity"));
    let got = search(&pool, &me, args.clone(), Some(&on)).await;
    assert!(
        hits(&got)
            .iter()
            .any(|h| h["slug"] == "mem/release/bump" && h["similarity"] == 1.0),
        "{got}"
    );
    let after = snap(&ps);
    let d: Vec<f64> = after.iter().zip(&before).map(|(a, b)| a - b).collect();
    assert!(d[0] >= 1.0, "응답 하나 이상");
    assert!(d[1] >= 1.0, "뜻으로만 잡힌 판올림 기억");
    assert!(d[2] - d[3] >= 1.0, "유사도 1.0 은 0.9 칸 위");
    assert!(d[4] >= 1.0, "버린 최고 0.4(0.45 칸)");
    assert!(d[5] >= 1.0 && d[6] >= 1.0, "on·off 처리 시간");

    // 폴백 원인 — 임베딩 500 은 embed_error, 지연은 embed_timeout, 준비 전은 embed_not_ready.
    let fb = |r: &str| {
        format!("harkroom_memory_search_fallbacks_total{{mode=\"search\",reason=\"{r}\"}}")
    };
    let (e0, t0, n0) = (
        metric(&fb("embed_error")),
        metric(&fb("embed_timeout")),
        metric(&fb("embed_not_ready")),
    );
    search(&pool, &me, json!({ "query": "배포 BOOM" }), Some(&on)).await;
    search(&pool, &me, json!({ "query": "배포 SLOW" }), Some(&on)).await;
    let cold = hybrid(&base, 0.5, false).await;
    search(&pool, &me, args.clone(), Some(&cold)).await;
    assert!(metric(&fb("embed_error")) > e0, "embed_error");
    assert!(metric(&fb("embed_timeout")) > t0, "embed_timeout");
    assert!(metric(&fb("embed_not_ready")) > n0, "embed_not_ready");

    // recall 도 mode=recall 로 센다.
    let r = "harkroom_memory_search_vector_only_hits_sum{mode=\"recall\"}";
    let r0 = metric(r);
    let mut recall = args.clone();
    recall["recall"] = json!(true);
    search(&pool, &me, recall, Some(&on)).await;
    assert!(metric(r) > r0, "recall 뜻으로만");
}
