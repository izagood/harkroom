//! `harkroom-server` — env: `DATABASE_URL` · `PORT`(기본 3500) ·
//! `CORS_ORIGINS`(TS 와 같은 허용 출처, 비면 요청 출처를 돌려줌 — `cors.rs`) · `TRUST_PROXY`(감사 `ip` 규칙, TS 와 같은 꼴 — `trust_proxy.rs`) ·
//! `DATABASE_WRITE_URL`(쓰기 역할, P3 — 없거나 권한이 모자라면 쓰는 줄을 켜지 않고 그 요청은 닫힌 답(404·`unsupported_call`)이 된다, `write.rs` 참고) ·
//! `HARKROOM_RUST_MIGRATE`(`1` 이면 기동 때 마이그레이션을 Rust 가 돌림, `only` 면 돌리고 서버로 뜨지 않고 끝남(성공 0·실패 1,
//! 마이그레이션 Job 용 — 이때 `DATABASE_URL` 은 없어도 된다), **기본 꺼짐** — S5.4 M1, `migrate.rs`) ·
//! `DATABASE_MIGRATE_URL`(그때 쓰는 DDL 역할 — 스위치를 켰는데 없으면 기동하지 않는다).
//! `HARKROOM_METRICS_TOKEN`(`/metrics` 하나에만 통하는 스크레이프용 Bearer 토큰 — 비면 꺼짐, 계정 토큰은 그대로 통한다, `auth.rs`).
//! `CLAIM_TOKEN_HASH`(호스팅 워크스페이스의 클레임 토큰 sha256 hex — 기동 때 `claim_token` 에 심는다, 틀린 형식이면 기동하지 않는다,
//! `claim_seed.rs`).
use harkroom_server::{claim_seed, db_trace, migrate, routes, schema, write};
use std::net::SocketAddr;

#[tokio::main]
async fn main() {
    // S5.4 M1 — 켰을 때만 스키마 대조보다 먼저 마이그레이션을 돌린다. TS 실행기와 같은 잠금 키라 동시에 떠도 한쪽씩 돈다.
    // `only` 면 여기서 끝난다 — 그래서 서버 env(`DATABASE_URL`)는 이 뒤에서 읽는다.
    let migrate_only = migrate::only(std::env::var("HARKROOM_RUST_MIGRATE").ok().as_deref());
    // 클레임 토큰 해시(TS `seedClaimToken` 과 같은 규칙) — 형식부터 본다. 틀리면 아무것도 하기 전에 기동을 거절한다.
    let claim = match claim_seed::parse(std::env::var("CLAIM_TOKEN_HASH").ok().as_deref()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("front: refusing to start — {e}");
            std::process::exit(1);
        }
    };
    // 직접 연결 입구 — 중계 주소가 있는데 키 파일이 틀리면 아무것도 하기 전에 거절한다.
    let direct_cfg = match harkroom_server::direct::Config::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("front: refusing to start - {e}");
            std::process::exit(1);
        }
    };
    let mut direct_parts = None;
    // 마이그레이션을 이 프로세스가 돌렸으면 그 DDL 역할로 바로 심는다(`only` Job 도 여기서 심고 끝난다). 아니면 쓰기 풀을 연 뒤 심는다.
    let mut claim_seeded = false;
    match migrate::config(|n| std::env::var(n).ok()) {
        Ok(None) => {}
        Ok(Some(url)) => match migrate::run_when_reachable(&url, migrate::REACHABLE_DEADLINE).await
        {
            Ok(applied) => {
                eprintln!("front: migrations applied: {}", applied.len());
                if let Some(hash) = &claim {
                    // DDL 역할 연결 하나 — 심고 바로 닫는다(서버 풀과 따로).
                    let res = match sqlx::PgPool::connect(&url).await {
                        Ok(p) => {
                            let r = claim_seed::seed(&p, hash).await;
                            p.close().await;
                            r
                        }
                        Err(e) => Err(e),
                    };
                    seeded_or_exit(res);
                    claim_seeded = true;
                }
                if migrate_only {
                    eprintln!("front: HARKROOM_RUST_MIGRATE=only — exiting without serving");
                    std::process::exit(0);
                }
            }
            Err(e) => {
                // 3 = 직전 시도가 끊긴 파일이라 멈춤(사람이 `HARKROOM_MIGRATE_RETRY` 로 다시) · 143 = SIGTERM — `migrate.rs`.
                eprintln!("front: refusing to start — {}", e.message);
                std::process::exit(e.exit_code);
            }
        },
        Err(e) => {
            eprintln!("front: refusing to start — {e}");
            std::process::exit(1);
        }
    }

    // 검색 표의 손 도구(옛 글 복사·대기줄 비우기·상태·견주기·대조) — 켜면 그것만 하고 끝난다.
    run_message_search_tool().await;

    // `UPSTREAM_URL`(옛 TS 서버)은 읽지 않는다 — TS 백엔드를 지웠다(11-21). 남아 있어도 무시한다.
    let db = std::env::var("DATABASE_URL").expect("DATABASE_URL is required");
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(3500);

    // 읽기 풀 — [`request_pool_options`]. outbox 리스너는 이 풀 밖의 전용 연결이다(`core::events::spawn_outbox_listener`).
    // 파드당 최대 연결은 [`request_pool_options`] 의 표를 본다(역할이 둘이라 한도도 역할마다 따로다).
    db_trace::install();
    let pool = db_trace::with_work(request_pool_options(READ_POOL_CONNECTIONS), "hk-read")
        .connect_with(db_trace::options(&db, "hk-read").expect("database url"))
        .await
        .expect("database");
    let applied = schema::applied_migrations(&pool)
        .await
        .expect("schema_migrations");
    // SW2 — 스위치 표의 사본. 읽기 풀로 한 번 읽고 30초마다 다시 읽는다(표·권한이 없으면 env 만으로 돈다).
    harkroom_server::core::switches::spawn_refresh(pool.clone()).await;
    let check = schema::compare(schema::KNOWN_MIGRATIONS, &applied);
    if !check.unknown.is_empty() {
        eprintln!(
            "front: DB has {} migration(s) this binary does not know (TS server is newer)",
            check.unknown.len()
        );
    }
    if !check.missing.is_empty() {
        eprintln!(
            "front: refusing to start — {} migration(s) not applied yet: {:?}",
            check.missing.len(),
            check.missing
        );
        std::process::exit(1);
    }
    let write = open_write_pool().await;
    check_relation_read(&pool).await;
    if let Some(w) = &write {
        // 승인 카드를 단계별로 정할 수 있는가 · 7일 허가를 시킨 사람과 위치에 묶을 수 있는가 — 안 되면 될 때까지 다시 확인한다.
        let every = harkroom_server::core::readiness::CHECK_EVERY;
        harkroom_server::core::decide_stage::watch(pool.clone(), w.clone(), every).await;
        harkroom_server::core::grant_key::watch(pool.clone(), w.clone(), every).await;
        harkroom_server::core::grant_place::watch(pool.clone(), w.clone()).await;
        enable_tool_work(&pool, w).await;
    }
    // 잠금 대기·풀 고갈 감시 — 풀 밖의 전용 연결(쓰기 역할 하나, 그 역할이 읽기 연결의 상태를 못 보면 읽기 역할로 하나 더). 풀이 바닥난 때에도 적으려고 따로 쥔다.
    if let (Some(w), Ok(url)) = (&write, std::env::var("DATABASE_WRITE_URL")) {
        tokio::spawn(db_trace::watch(
            url,
            Some(db.clone()),
            vec![
                ("read_pool_full", pool.clone()),
                ("write_pool_full", w.clone()),
            ],
        ));
    }
    require_wake(&pool, write.as_ref()).await;
    if let (Some(hash), false) = (&claim, claim_seeded) {
        seed_claim_with_write_pool(write.as_ref(), hash).await;
    }
    let embedder = spawn_embed();
    enable_memory_hybrid(&pool, embedder.as_ref()).await;
    harkroom_server::core::search_rest::warn_if_c_ctype(&pool).await;
    let search_worker = enable_search_table(&pool).await;
    // 감사 `ip` 규칙 — TS `TRUST_PROXY` 와 같은 꼴. 모르는 값이면 기동하지 않는다(TS 와 같다).
    let trust =
        match harkroom_server::trust_proxy::parse(std::env::var("TRUST_PROXY").ok().as_deref()) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("front: refusing to start — {e}");
                std::process::exit(1);
            }
        };
    eprintln!(
        "front: trust proxy {}",
        match &trust {
            harkroom_server::trust_proxy::TrustProxy::None => "off".to_string(),
            harkroom_server::trust_proxy::TrustProxy::All => "all (not recommended)".to_string(),
            harkroom_server::trust_proxy::TrustProxy::Hops(n) => format!("{n} hops"),
            harkroom_server::trust_proxy::TrustProxy::Cidrs(c) => format!("{} cidr(s)", c.len()),
        }
    );
    let has_write = write.is_some();
    let state = routes::AppState {
        pool,
        write,
        trust: std::sync::Arc::new(trust),
        cors: std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(
            std::env::var("CORS_ORIGINS").ok().as_deref(),
        )),
        metrics_token: harkroom_server::auth::MetricsToken::from_env_value(
            std::env::var("HARKROOM_METRICS_TOKEN").ok().as_deref(),
        ),
    };
    let mut active = routes::active(routes::MOVED);
    active.extend(routes::active(routes::writes_for(&state)));
    eprintln!("front: rust routes {active:?}");
    // `HARKROOM_CORE` 는 더 읽지 않는다 — 코어는 늘 Rust 다(TS 서버는 11-21 걷었다). 옛 매니페스트가 넣는 값은 한 릴리스 동안 받아 두고 무시한다.
    if let Some(v) = std::env::var("HARKROOM_CORE")
        .ok()
        .filter(|v| v.trim() != "rust")
    {
        eprintln!("front: HARKROOM_CORE={v:?} is ignored (core is always rust)");
    }
    // C2a — 오퍼레이터 코어는 쓰기 풀에 오퍼레이터 권한이 다 있을 때만 선다. 아니면 `/operator`·`/operators*` 는 TS 에 남는다
    // (소켓과 REST 는 한 허브를 나눠야 하므로 함께 옮기거나 함께 남긴다).
    let operator_write = match &state.write {
        Some(w) => match write::missing_operator_privileges(w).await {
            Ok(m) if m.is_empty() => Some(w.clone()),
            Ok(m) => {
                eprintln!("front: operator core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                None
            }
            Err(e) => {
                eprintln!(
                    "front: operator core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                None
            }
        },
        _ => None,
    };
    // 신호 E — 아래로 전하는 멈춤(`cancel_down`)의 권한. 빠지면 스위치가 켜져 있어도 그 길만 닫는다(사람의 멈춤 자체는 그대로).
    if let Some(w) = &state.write {
        let missing = match write::missing_in(
            w,
            harkroom_server::core::cancel_down::CANCEL_DOWN_PRIVILEGES,
            &[],
        )
        .await
        {
            Ok(m) if m.is_empty() => false,
            Ok(m) => {
                eprintln!("front: cancel-down off — missing privileges {m:?}");
                true
            }
            Err(e) => {
                eprintln!(
                    "front: cancel-down off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                true
            }
        };
        harkroom_server::core::cancel_down::set_missing(missing);
    }
    // C4b ④-a — MCP `inbox.read`. 쓰기 풀에 읽음 시각 칸 권한이 있을 때만 — 아니면 TS 에 남는다.
    let inbox_write = match &state.write {
        Some(w) => {
            match write::missing_in(
                w,
                harkroom_server::core::mcp::writes::INBOX_READ_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp inbox.read core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp inbox.read core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 MCP 2 — MCP `pr.watch`. 쓰기 풀에 감시 넣기·판정이 읽는 칸이 다 있을 때만 — 아니면 TS 에 남는다.
    let pr_watch_write = match &state.write {
        Some(w) => {
            match write::missing_in(
                w,
                harkroom_server::core::mcp::pr_watch::PR_WATCH_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp pr.watch core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp pr.watch core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 MCP 4 — MCP `automation.propose`. 쓰기 풀에 제안 행 INSERT 칸·returning SELECT 칸이 다 있을 때만 — 아니면 TS 에 남는다.
    let automation_write = match &state.write {
        Some(w) => {
            match write::missing_in(
                w,
                harkroom_server::core::mcp::automation_propose::AUTOMATION_PROPOSE_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp automation.propose core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp automation.propose core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 MCP 5 — MCP `automation.run`. 쓰기 풀에 회차 INSERT·셈 칸, 잠금용 UPDATE 칸, 시간당 상한에 닿았을 때의
    // 끄기·위임장 끝내기 칸(「지금 한 번」과 같은 칸)이 다 있을 때만 — 아니면 TS 에 남는다.
    let automation_run_write = match &state.write {
        Some(w) => {
            let need: Vec<(&str, &str)> =
                harkroom_server::core::mcp::automation_run::AUTOMATION_RUN_PRIVILEGES
                    .iter()
                    .chain(
                        harkroom_server::core::automation_run_now::AUTOMATION_RUN_NOW_PAUSE_PRIVILEGES,
                    )
                    .copied()
                    .collect();
            match write::missing_in(w, &need, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp automation.run core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp automation.run core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 MCP 6 — MCP `grant.delegate`(거절·원인 없는 새 위임). 쓰기 풀에 `GRANT_DELEGATE_PRIVILEGES` 가 다 있을 때만 — 아니면 TS 에 남는다.
    let grant_delegate_write = match &state.write {
        Some(w) => {
            match write::missing_in(
                w,
                harkroom_server::core::mcp::grant_delegate::GRANT_DELEGATE_PRIVILEGES,
                harkroom_server::core::mcp::grant_delegate::GRANT_DELEGATE_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp grant.delegate core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp grant.delegate core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C4b ④-a(2/2) — MCP `bg.claim`. 쓰기 풀에 bg_job 고르기·집기 권한이 있을 때만 — 아니면 TS 에 남는다.
    let bg_write = match &state.write {
        Some(w) => {
            match write::missing_in(
                w,
                harkroom_server::core::mcp::bg_claim::BG_CLAIM_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp bg.claim core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp bg.claim core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 백그라운드 회차의 기억 쓰기 — 권한이 모자라면 회차 쓰기만 꺼진다(일반 턴의 기억 쓰기는 그대로).
    let bg_mem_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::mcp::bg_write as b;
            match write::missing_in(w, b::BG_WRITE_PRIVILEGES, b::BG_WRITE_SEQUENCES).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp background memory writes off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp background memory writes off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C4b ④-a(2/2) — MCP `bg.complete`(러너 길). 쓰기 풀에 회차 닫기·메모 보관 권한이 있을 때만 — 아니면 TS 에 남는다.
    let bg_complete_write = match &state.write {
        Some(w) => {
            match write::missing_in(
                w,
                harkroom_server::core::mcp::bg_complete::BG_COMPLETE_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp bg.complete core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp bg.complete core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C4b ⑥ G1 — MCP 권한 좁히기(`grant.revoke`·`permission.revoke`). 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS 가 답한다.
    let grant_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::mcp::grant_writes as g;
            match write::missing_in(
                w,
                g::GRANT_REVOKE_PRIVILEGES,
                g::GRANT_REVOKE_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp grant write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp grant write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    let react_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::msg_react as r;
            match write::missing_in(
                w,
                r::MESSAGE_REACTION_PRIVILEGES,
                r::MESSAGE_REACTION_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: reaction core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: reaction core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 CH1 — 사이드바 섹션 쓰기. 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let section_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::sections_write as s;
            match write::missing_in(w, s::SECTION_WRITE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: section write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: section write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 CH3c — 채널 선호·옛 섹션 이름. 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let pref_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::channel_pref_write as p;
            match write::missing_in(w, p::PREF_WRITE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: channel pref write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: channel pref write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AC1 — 내 상태·에이전트 PAT. 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let account_self_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::account_self as a;
            match write::missing_in(
                w,
                a::ACCOUNT_SELF_PRIVILEGES,
                a::ACCOUNT_SELF_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: account self core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: account self core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AC4 — handle 바꾸기(me·admin). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let account_handle_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::account_handle as a;
            match write::missing_in(
                w,
                a::ACCOUNT_HANDLE_PRIVILEGES,
                a::ACCOUNT_HANDLE_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: account handle core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: account handle core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AT2 — 자동화 수신 끄기(`DELETE /automations/{id}/ingress`). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let automations_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::automations_write as k;
            match write::missing_in(w, k::AUTOMATIONS_WRITE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: automations write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: automations write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AT5 — 자동화 만들기(`POST /automations`). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let automation_create = match &state.write {
        Some(w) => {
            use harkroom_server::core::automation_create as k;
            match write::missing_in(w, k::AUTOMATION_CREATE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: automation create core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: automation create core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AT4 — 자동화 제안 승인(`POST /automations/{id}/approve`). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let automation_approve = match &state.write {
        Some(w) => {
            use harkroom_server::core::automation_approve as k;
            match write::missing_in(w, k::AUTOMATION_APPROVE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: automation approve core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: automation approve core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AT3 — 자동화 「지금 한 번」(`POST /automations/{id}/run`). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let automation_run_now = match &state.write {
        Some(w) => {
            use harkroom_server::core::automation_run_now as k;
            let need: Vec<(&str, &str)> = k::AUTOMATION_RUN_NOW_PRIVILEGES
                .iter()
                .chain(k::AUTOMATION_RUN_NOW_PAUSE_PRIVILEGES)
                .copied()
                .collect();
            match write::missing_in(w, &need, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: automation run-now core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: automation run-now core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AT8 — 수신 켜기(`POST /automations/{id}/ingress`). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let automation_ingress_issue = match &state.write {
        Some(w) => {
            use harkroom_server::core::automation_ingress_issue as k;
            match write::missing_in(w, k::PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!(
                        "front: automation ingress issue core off — missing privileges {m:?}"
                    );
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: automation ingress issue core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AT7 — 들어오는 hook(github·generic). 잠금: 읽기 풀에 수신 비밀 칸 SELECT 가 있을 때만.
    // S5.4 AT7 — hook 의 회차 만들기(generic). 쓰기 풀에 run-now 와 같은 칸이 다 있을 때만 — 아니면 그 단계는 TS 로 넘긴다.
    let automation_hooks_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::automation_hooks as k;
            match write::missing_in(w, &k::write_privileges(), &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                _ => None,
            }
        }
        _ => None,
    };
    let automation_hooks_on = {
        use harkroom_server::core::automation_hooks as k;
        match write::missing_in(&state.pool, k::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: automation hooks core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: automation hooks core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 결정 5 — 자동화 지우기(`DELETE /automations/{id}`) + 위임 끝 카드 갱신(`core::perm_card`). 두 겹 잠금.
    let automation_delete = match &state.write {
        Some(w) => {
            use harkroom_server::core::{automation_delete as k, perm_card as pc};
            let need = [k::AUTOMATION_DELETE_PRIVILEGES, pc::PERM_CARD_PRIVILEGES].concat();
            match write::missing_in(w, &need, pc::PERM_CARD_SEQUENCE_PRIVILEGES).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: automation delete core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: automation delete core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 MD2 — 위임장 줄 빼기(`DELETE /mandates/{id}/lines/{lineId}`) + 카드 `message.updated`. 두 겹 잠금.
    let mandate_line_revoke = match &state.write {
        Some(w) => {
            use harkroom_server::core::{mandate_line_revoke as k, perm_card as pc};
            let need = [k::MANDATE_LINE_REVOKE_PRIVILEGES, pc::PERM_CARD_PRIVILEGES].concat();
            match write::missing_in(w, &need, pc::PERM_CARD_SEQUENCE_PRIVILEGES).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mandate line revoke core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mandate line revoke core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 일에 더한 허락 빼기(`DELETE /permission-requests/{request}/line`). 권한이 모자라면 이 길만 닫고 기동은 막지 않는다 —
    // 카드도 빼기를 권하지 않는다.
    let work_line_revoke = match &state.write {
        Some(w) => {
            use harkroom_server::core::{perm_card as pc, work_line_revoke as k};
            let need = [k::WORK_LINE_REVOKE_PRIVILEGES, pc::PERM_CARD_PRIVILEGES].concat();
            match write::missing_in(w, &need, pc::PERM_CARD_SEQUENCE_PRIVILEGES).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: work line revoke core off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: work line revoke core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AT6 — 자동화 고치기(`PATCH /automations/{id}`) + 위임 끝 카드 갱신. 두 겹 잠금.
    let automation_patch = match &state.write {
        Some(w) => {
            use harkroom_server::core::{automation_patch as k, perm_card as pc};
            let need = [k::AUTOMATION_PATCH_PRIVILEGES, pc::PERM_CARD_PRIVILEGES].concat();
            match write::missing_in(w, &need, pc::PERM_CARD_SEQUENCE_PRIVILEGES).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: automation patch core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: automation patch core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 결정 5 — 소유자의 [위임 끝](`POST /mandates/{id}/end`) + 위임 끝 카드 갱신(`core::perm_card`). 두 겹 잠금.
    let mandate_end = match &state.write {
        Some(w) => {
            use harkroom_server::core::{mandate_end as k, perm_card as pc};
            let need = [k::MANDATE_END_PRIVILEGES, pc::PERM_CARD_PRIVILEGES].concat();
            match write::missing_in(w, &need, pc::PERM_CARD_SEQUENCE_PRIVILEGES).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mandate end core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mandate end core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // API 키 연결 관리 길(`/exec/key-links`, 사람만). 쓰기 풀에 그 표와 소유자 판정 칸 권한이 다 있을 때만 붙인다.
    // 새 기능이라 GRANT 가 늦어도 기동은 막지 않는다(`refuse_missing_grants` 를 부르지 않는다) — 이 길만 닫힌다.
    let exec_combo = match &state.write {
        Some(w) => {
            use harkroom_server::core::exec_combo as k;
            let needed = [k::EXEC_COMBO_PRIVILEGES, k::EXEC_COMBO_LOOKUP_PRIVILEGES].concat();
            match write::missing_in(w, &needed, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: exec combo off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: exec combo off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // CR1 — 실행 자격 줄 관리 길(`/exec/credentials`, 사람만). 조합 길과 따로 켠다 — 새 표의 GRANT 가 늦어도 조합 길은 그대로 돈다.
    let exec_credential = match &state.write {
        Some(w) => {
            use harkroom_server::core::exec_credential as k;
            let needed = [
                k::EXEC_CREDENTIAL_PRIVILEGES,
                k::EXEC_CREDENTIAL_LOOKUP_PRIVILEGES,
            ]
            .concat();
            match write::missing_in(w, &needed, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: exec credential off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: exec credential off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 풀 줄 이름 바꾸기(`PATCH /exec/credentials/{id}`) — `exec_credential.name` UPDATE 가 있을 때만. 없어도 나머지 자격 길은 돈다.
    let exec_credential_rename = match &exec_credential {
        Some(w) => {
            use harkroom_server::core::exec_credential as k;
            match write::missing_in(w, k::EXEC_CREDENTIAL_RENAME_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: exec credential rename off — missing privileges {m:?}");
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: exec credential rename off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        None => false,
    };
    // 회사/개인 표시 바꾸기(`PUT /exec/credentials/{id}/account-side`, 325) — 그 칸의 UPDATE 가 있을 때만. 없어도 나머지 자격 길은 돈다.
    let account_side = match &exec_credential {
        Some(w) => {
            let needed = harkroom_server::core::account_side::PRIVILEGES;
            match write::missing_in(w, needed, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: account side off — missing privileges {m:?}");
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: account side off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        None => false,
    };
    // 외부 실행 에이전트의 입구. 권한이 모자라면 달지 않는다.
    let external_bot =
        harkroom_server::core::external_bot::load(state.write.as_ref(), &state.trust).await;
    // 서버가 맡는 MCP 로그인(`HARKROOM_MCP_LOGIN=on`, 기본 꺼짐). 권한·키링이 다 있을 때만.
    let mcp_login =
        harkroom_server::core::mcp_login_routes::load(state.write.as_ref(), &state.trust).await;
    // 외부 실행 에이전트 관리. 권한과 비밀 보관소의 키가 있을 때만.
    let external_admin = harkroom_server::core::external_admin::load(
        &state.pool,
        state.write.as_ref(),
        &state.trust,
    )
    .await;
    // K1 — 키 넣기 한 동작(`POST /exec/agents/{agentId}/keys`). 권한·키링이 다 있을 때만. 없어도 나머지 자격 길은 돈다.
    let exec_key_enter = match &exec_credential {
        Some(w) => {
            use harkroom_server::core::exec_key_enter as k;
            match write::missing_in(w, &k::privileges(), &[]).await {
                Ok(m) if m.is_empty() => {
                    match k::load_state(w.clone(), state.trust.clone()).await {
                        Ok(Some(st)) => Some(st),
                        Ok(None) => {
                            eprintln!("front: exec key enter off — secret store has no usable key");
                            None
                        }
                        Err(e) => {
                            eprintln!("front: exec key enter off — {e}");
                            None
                        }
                    }
                }
                Ok(m) => {
                    eprintln!("front: exec key enter off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: exec key enter off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // 외부 실행 에이전트 부르기를 적을 권한과 웹훅 워커.
    harkroom_server::core::external_live::load(state.write.as_ref()).await;
    harkroom_server::loops::external_delivery::load(state.write.as_ref()).await;
    // 키 줄을 쓸 기기 적기(migration 298) — 권한이 없으면 이 기록만 꺼지고 키 넣기는 그대로 돈다.
    if let Some(w) = &exec_credential {
        use harkroom_server::core::exec_line_device as d;
        match write::missing_in(w, d::LINE_DEVICE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {
                d::enable();
                // 기기 목록 바꾸기는 지우기 권한이 더 있어야 한다.
                match write::missing_in(w, d::DEVICE_SET_PRIVILEGES, &[]).await {
                    Ok(m) if m.is_empty() => d::enable_set(),
                    Ok(m) => eprintln!("front: exec key devices off — missing privileges {m:?}"),
                    Err(e) => eprintln!(
                        "front: exec key devices off — privilege check failed ({})",
                        db_trace::kind(&e)
                    ),
                }
            }
            Ok(m) => eprintln!("front: exec line device off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: exec line device off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // AG2 — 새 에이전트에 「기기 로그인」 줄 + 「설정함」 표지를 만들 때 같이 넣는다. 자격 줄 권한이 다 있을 때만.
    if exec_credential.is_some() {
        harkroom_server::core::exec_credential::enable_create_seed();
    }
    // K2 — 「키 넣기」 줄을 목록에서 빼면 그 키(비밀)도 같이 지운다. 권한이 없으면 빼기는 옛 동작(목록에서만)이다.
    if let Some(w) = &exec_credential {
        use harkroom_server::core::exec_key_remove as k;
        match write::missing_in(w, k::KEY_REMOVE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {
                k::enable();
                // K2c — 에이전트를 지울 때도 같이 지운다. 권한이 더 필요하다 — 없으면 이것만 꺼진다.
                match write::missing_in(w, k::AGENT_DROP_PRIVILEGES, &[]).await {
                    Ok(m) if m.is_empty() => k::enable_agent_drop(),
                    Ok(m) => eprintln!("front: exec key agent drop off — missing privileges {m:?}"),
                    Err(e) => eprintln!(
                        "front: exec key agent drop off — privilege check failed ({})",
                        db_trace::kind(&e)
                    ),
                }
            }
            Ok(m) => eprintln!("front: exec key remove off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: exec key remove off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // K2b — 키 바꾸기(`PUT /exec/agents/{agentId}/keys/{credentialId}/value`). 권한·키링이 다 있을 때만. 없으면 이 길만 안 붙는다.
    let exec_key_replace = match &exec_credential {
        Some(w) => {
            use harkroom_server::core::exec_key_replace as k;
            match write::missing_in(w, &k::privileges(), &[]).await {
                Ok(m) if m.is_empty() => {
                    match harkroom_server::core::exec_key_enter::load_state(
                        w.clone(),
                        state.trust.clone(),
                    )
                    .await
                    {
                        Ok(Some(st)) => Some(st),
                        Ok(None) => {
                            eprintln!(
                                "front: exec key replace off — secret store has no usable key"
                            );
                            None
                        }
                        Err(e) => {
                            eprintln!("front: exec key replace off — {e}");
                            None
                        }
                    }
                }
                Ok(m) => {
                    eprintln!("front: exec key replace off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: exec key replace off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // 키를 한곳에서 넣고 다루기(`/exec/keys*`). 권한·키링이 다 있을 때만 — 없으면 이 길만 안 붙는다(404).
    let exec_key_central = match &exec_credential {
        Some(w) => {
            use harkroom_server::core::exec_key_central as k;
            match write::missing_in(w, &k::privileges(), &[]).await {
                Ok(m) if m.is_empty() => {
                    match harkroom_server::core::exec_key_enter::load_state(
                        w.clone(),
                        state.trust.clone(),
                    )
                    .await
                    {
                        Ok(Some(st)) => {
                            k::enable();
                            Some(st)
                        }
                        Ok(None) => {
                            eprintln!(
                                "front: exec key central off — secret store has no usable key"
                            );
                            None
                        }
                        Err(e) => {
                            eprintln!("front: exec key central off — {e}");
                            None
                        }
                    }
                }
                Ok(m) => {
                    eprintln!("front: exec key central off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: exec key central off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // 넣은 키의 설정 고치기(`/exec/keys/{credentialId}/settings`). 권한·키링이 다 있을 때만 — 없으면 이 길만 안 붙는다(404).
    let exec_key_edit = match &exec_credential {
        Some(w) => {
            use harkroom_server::core::exec_key_edit as k;
            match write::missing_in(w, &k::privileges(), &[]).await {
                Ok(m) if m.is_empty() => {
                    match harkroom_server::core::exec_key_enter::load_state(
                        w.clone(),
                        state.trust.clone(),
                    )
                    .await
                    {
                        Ok(Some(st)) => Some(st),
                        Ok(None) => {
                            eprintln!("front: exec key edit off — secret store has no usable key");
                            None
                        }
                        Err(e) => {
                            eprintln!("front: exec key edit off — {e}");
                            None
                        }
                    }
                }
                Ok(m) => {
                    eprintln!("front: exec key edit off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: exec key edit off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // 키 주소가 주는 모델 목록(326). 표 권한이 없으면 목록만 꺼진다 — 키를 넣고 쓰는 길은 그대로다.
    if let Some(w) = &exec_credential {
        use harkroom_server::core::exec_key_models as k;
        match write::missing_in(w, k::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => k::enable(),
            Ok(m) => eprintln!("front: exec key models off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: exec key models off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 비밀 목록의 `connections` 칸 — 읽기 풀이 연결 표를 읽을 수 있을 때만. 없으면 그 칸만 빠진다.
    {
        use harkroom_server::core::exec_key_central as k;
        match write::missing_in(&state.pool, k::CONNECTIONS_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => k::enable_connections(),
            Ok(m) => eprintln!("front: secret connections off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: secret connections off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // K3 — 「키 넣기」 비밀의 지킴(이름으로 못 꺼냄·넣는 사람 좁히기). 권한이 없으면 둘 다 옛 동작이다.
    if let Some(w) = &state.write {
        use harkroom_server::core::exec_key_guard as k;
        match write::missing_in(w, k::GUARD_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => k::enable(),
            Ok(m) => eprintln!("front: exec key guard off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: exec key guard off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 주인이 자기 에이전트의 정의를 고칠 때 자기 비밀의 허락을 남기기. 권한이 없으면 옛 규칙(전부 정지)이다.
    if let Some(w) = &state.write {
        use harkroom_server::core::grant_keep as k;
        match write::missing_in(w, k::KEEP_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => k::enable(),
            Ok(m) => eprintln!("front: grant keep off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: grant keep off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // AG1 — 줄 상태 읽기(`GET /exec/agents/{agentId}/lines`). 읽기 권한이 다 있을 때만. 없어도 나머지 자격 길은 돈다.
    let exec_line_status = match &exec_credential {
        Some(w) => {
            use harkroom_server::core::exec_line_status as k;
            match write::missing_in(w, k::LINE_STATUS_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => {
                    // AG4 — 기기 더하기 판정·기기+줄 한 tx 는 실행 자격 길과 줄 상태 읽기가 다 될 때만(스위치는 device_allow 가 본다).
                    harkroom_server::core::device_allow::enable_lines();
                    // R5c — 줄 상태 답의 한도 표지. 표지 표를 읽는 권한이 없으면 표지만 빠진다(줄 상태는 그대로).
                    match write::missing_in(w, k::LINE_LIMIT_PRIVILEGES, &[]).await {
                        Ok(m) if m.is_empty() => k::enable_limits(),
                        Ok(m) => {
                            eprintln!("front: exec line limit marks off — missing privileges {m:?}")
                        }
                        Err(_) => {
                            eprintln!("front: exec line limit marks off — privilege check failed")
                        }
                    }
                    true
                }
                Ok(m) => {
                    eprintln!("front: exec line status off — missing privileges {m:?}");
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: exec line status off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        None => false,
    };
    // S5.4 — API 연결 지우기(`DELETE /connectors/{id}`). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만. PATCH 는 TS.
    let connectors_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::connectors_write as k;
            match write::missing_in(w, k::CONNECTORS_WRITE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: connectors write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: connectors write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — API 연결 만들기·고치기. 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let connectors_upsert = match &state.write {
        Some(w) => {
            use harkroom_server::core::connectors_upsert as k;
            match write::missing_in(w, k::CONNECTORS_UPSERT_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: connectors upsert core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: connectors upsert core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AC4 — 초대 만들기(메일 없는 것)·취소. 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let invites_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::invites_write as k;
            match write::missing_in(w, k::INVITES_WRITE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: invites write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: invites write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — GET /agent/config. 잠금: 쓰기 풀에 그 권한이 다 있을 때만.
    let agent_config_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::agent_config_read as k;
            match write::missing_in(w, k::AGENT_CONFIG_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: agent config core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: agent config core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 공통 지시문(`/shared-instructions`). 잠금: 쓰기 풀에 그 권한이 다 있을 때만 — 없으면 이 길만 꺼진다.
    let shared_instructions_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::shared_instructions as k;
            use harkroom_server::core::shared_instructions_apply as ap;
            let need = [k::SHARED_INSTRUCTIONS_PRIVILEGES, ap::APPLY_PRIVILEGES].concat();
            match write::missing_in(w, &need, &[]).await {
                Ok(m) if m.is_empty() => {
                    // 싣기와 저장을 같이 켠다 — 저장된 글이 허락 처리 없이 실리는 서버가 없게.
                    ap::enable_delivery();
                    k::enable_writes();
                    Some(w.clone())
                }
                Ok(m) => {
                    eprintln!("front: shared instructions off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: shared instructions off — privilege check failed ({})",
                        e.as_database_error().map_or("io", |_| "db")
                    );
                    // 권한이 없는 것이 아니라 모르는 것이다 — 싣기는 켜 둔다. 못 읽으면 규칙 없이 도는 대신 턴이 시작되지 않는다.
                    ap::enable_delivery();
                    None
                }
            }
        }
        None => None,
    };
    // S5.4 AC4 — keys PUT·agent/activity. 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let keys_activity_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::account_keys_activity as k;
            match write::missing_in(w, k::KEYS_ACTIVITY_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: keys/activity core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: keys/activity core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 AU1 — 인증 가벼운 줄(me·logout·재설정 알림). 잠금: 쓰기 풀에 그 권한이 다 있을 때만.
    let auth_light_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::auth_light as a;
            match write::missing_in(w, a::AUTH_LIGHT_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: auth light core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: auth light core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 SE1 — 비밀 REST 읽기·지우기. 잠금: 쓰기 풀에 그 권한이 다 있을 때만.
    // S5.4 SE2 — 비밀 부여(`PUT /secrets/{id}/grants`). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let secret_grant_give = match &state.write {
        Some(w) => {
            use harkroom_server::core::secret_grant_give as k;
            match write::missing_in(w, k::SECRET_GRANT_GIVE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: secret grant give core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: secret grant give core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 SE3 — 비밀 쓰기(`POST /secrets`·`PATCH /secrets/{id}`·`PUT /secrets/{id}/value`). 잠금:
    // 쓰기 풀에 그 칸 권한이 다 있고, 키 env 를 읽어 DB 확인값과 맞춰 볼 수 있을 때만(키가 없거나 틀리면 TS 처럼 409 로 답한다).
    let secret_writes = match &state.write {
        Some(w) => {
            use harkroom_server::core::secret_writes as k;
            match write::missing_in(w, &k::privileges(), &[]).await {
                Ok(m) if m.is_empty() => {
                    match k::load_state(state.pool.clone(), w.clone(), state.trust.clone()).await {
                        Ok(st) => Some(st),
                        Err(e) => {
                            eprintln!("front: secret writes core off — secret keys: {e}");
                            None
                        }
                    }
                }
                Ok(m) => {
                    eprintln!("front: secret writes core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: secret writes core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 소유자 보기 `POST /secrets/{id}/reveal`. 잠금: 쓰기 풀에 그 칸 권한이 다 있고,
    // 키 env 를 읽어 DB 확인값과 맞춰 볼 수 있을 때만. 아니면 TS 에 남는다(`secret_reveal.rs` 머리말).
    let secret_reveal = match &state.write {
        Some(w) => {
            use harkroom_server::core::secret_reveal as k;
            match write::missing_in(w, &k::privileges(), k::SECRET_REVEAL_SEQUENCES).await {
                Ok(m) if m.is_empty() => {
                    match k::load_state(state.pool.clone(), w.clone(), state.trust.clone()).await {
                        Ok(st) => Some(st),
                        Err(e) => {
                            eprintln!("front: secret reveal core off — secret keys: {e}");
                            None
                        }
                    }
                }
                Ok(m) => {
                    eprintln!("front: secret reveal core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: secret reveal core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 SE4 — `GET /agent/secret-create`. 잠금: 쓰기 풀에 그 칸 권한이 다 있고, 키 env 를 읽어
    // DB 확인값과 맞춰 볼 수 있을 때만. `POST /agent/secrets`·`/agent/secrets/rotate`(generate·import)는 아래 두 겹 잠금을 더 본다.
    let agent_secret_create = match &state.write {
        Some(w) => {
            use harkroom_server::core::agent_secret_create as k;
            match write::missing_in(w, &k::privileges(), &[]).await {
                Ok(m) if m.is_empty() => match k::load_state(w.clone()).await {
                    Ok(st) => Some(st),
                    Err(e) => {
                        eprintln!("front: agent secret create core off — secret keys: {e}");
                        None
                    }
                },
                Ok(m) => {
                    eprintln!("front: agent secret create core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: agent secret create core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `POST /agent/secrets/reveal`. 잠금: 쓰기 풀에 그 칸 권한이 다 있고, 키 env 를 읽어
    // DB 확인값과 맞춰 볼 수 있을 때만. 아니면 TS 에 남는다(`agent_secret_reveal.rs` 머리말).
    let agent_secret_reveal = match &state.write {
        Some(w) => {
            use harkroom_server::core::agent_secret_reveal as k;
            match write::missing_in(w, &k::privileges(), k::AGENT_SECRET_REVEAL_SEQUENCES).await {
                Ok(m) if m.is_empty() => match k::load_state(w.clone()).await {
                    Ok(st) => {
                        // CR2 — 자격 줄 해석(스레드 고정 → 에이전트 기본 → 로컬)은 자격 줄 기능(CR1)이 켜져 있고 그 칸 권한이
                        // 다 있을 때만 켠다. 없으면 두 길(`/agent/exec-combo*`)을 붙이지 않는다.
                        use harkroom_server::core::agent_exec_credential as xc;
                        let credential = exec_credential.is_some()
                            && match write::missing_in(w, xc::AGENT_EXEC_CREDENTIAL_PRIVILEGES, &[])
                                .await
                            {
                                Ok(m) if m.is_empty() => true,
                                Ok(m) => {
                                    eprintln!(
                                        "front: agent exec credential resolve off — missing privileges {m:?}"
                                    );
                                    false
                                }
                                Err(e) => {
                                    eprintln!(
                                        "front: agent exec credential resolve off — privilege check failed ({})",
                                        db_trace::kind(&e)
                                    );
                                    false
                                }
                            };
                        if credential {
                            // 자격 목록·사람 길이 이 풀로 판정한다.
                            xc::enable(w.clone());
                            enable_lease_pick(w).await;
                            enable_cred_tier(w).await;
                            enable_run_resolve(w).await;
                        }
                        Some(st.with_credential(credential))
                    }
                    Err(e) => {
                        eprintln!("front: agent secret reveal core off — secret keys: {e}");
                        None
                    }
                },
                Ok(m) => {
                    eprintln!("front: agent secret reveal core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: agent secret reveal core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 문지기·비밀 기기 판정·단계 고르기가 모두 정해진 뒤에 부른다.
    if let Some(w) = &state.write {
        enable_run_device(w).await;
    }
    // `POST /agent/secrets`·`/agent/secrets/rotate` — 두 줄이 닿는 칸이 다 있을 때만(`agent_secret_create.rs` 머리말).
    let agent_secret_write_ok = match (&agent_secret_create, &state.write) {
        (Some(_), Some(w)) => {
            use harkroom_server::core::agent_secret_create as k;
            match write::missing_in(w, &k::write_privileges(), &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!(
                        "front: agent secret create/rotate core off — missing privileges {m:?}"
                    );
                    refuse_missing_grants(&m);
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: agent secret create/rotate core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        _ => false,
    };
    let secrets_read_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::secrets_read as s;
            match write::missing_in(w, s::SECRETS_READ_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: secrets read core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: secrets read core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 MI3 — `GET /settings/projection`. 잠금: 읽기 풀에 그 권한이 있을 때만. PUT 은 언제나 TS(투영 폴러가 TS 메모리에 있다).
    let settings_rest_on = {
        use harkroom_server::core::settings_rest as s;
        match write::missing_in(&state.pool, s::SETTINGS_REST_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: settings rest core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: settings rest core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // env 정리 ⑤-a — 워크스페이스·에이전트 한도를 DB 에서 읽는다(DB → env → 기본). 읽기 칸 권한이 없으면 env 로 머문다.
    // 첫 읽기는 라우터를 짜기 전에 끝낸다(검토 게이트 경고 줄 등이 DB 값을 본다). 그 뒤 1분마다 새로 읽는다.
    let workspace_limits_on = {
        use harkroom_server::core::workspace_limits as wl;
        match write::missing_in(&state.pool, wl::WORKSPACE_LIMITS_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {
                if let Err(e) = wl::refresh(&state.pool).await {
                    eprintln!(
                        "front: workspace limits — first read failed ({}), env until the next read",
                        db_trace::kind(&e)
                    );
                }
                wl::spawn_refresh(state.pool.clone());
                eprintln!("front: workspace limits from db on");
                true
            }
            Ok(m) => {
                eprintln!(
                    "front: workspace limits from db off — missing privileges {m:?} (env only)"
                );
                false
            }
            Err(e) => {
                eprintln!(
                    "front: workspace limits from db off — privilege check failed ({}) (env only)",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    let workspace_limits_write = match (&state.write, workspace_limits_on) {
        (Some(w), true) => {
            use harkroom_server::core::workspace_limits as wl;
            match write::missing_in(w, wl::WORKSPACE_LIMITS_WRITE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: workspace limits write off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: workspace limits write off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // `PUT /settings/projection` — 읽기 줄이 섰고 쓰기 풀에 그 칸 권한이 있을 때만(아니면 TS).
    let settings_projection_write = match (&state.write, settings_rest_on) {
        (Some(w), true) => {
            use harkroom_server::core::settings_rest as s;
            match write::missing_in(w, s::SETTINGS_PROJECTION_WRITE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: settings projection write off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: settings projection write off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // H8b — 하네스 집합(`agent_harness`)을 읽을 수 있으면 스레드 지정의 `stale` 을 집합 기준으로, model-options 에 하네스별 목록을.
    // 없어도 기동은 거절하지 않는다(옛 판정으로 남는다) — 판올림 GRANT 전 서버가 그대로 돈다.
    {
        use harkroom_server::core::thread_models_read as tm;
        use std::sync::atomic::Ordering;
        let set = matches!(write::missing_in(&state.pool, tm::HARNESS_SET_PRIVILEGES, &[]).await, Ok(m) if m.is_empty());
        let models = matches!(write::missing_in(&state.pool, tm::HARNESS_MODEL_READ_PRIVILEGES, &[]).await, Ok(m) if m.is_empty());
        tm::READ_HARNESS_SET.store(set, Ordering::Relaxed);
        tm::READ_HARNESS_MODELS.store(models, Ordering::Relaxed);
        eprintln!("front: thread models harness set read={set} models={models}");
    }
    // S5.4 TM1 — 스레드 모델 지정 읽기(`GET /channels/{id}/threads/{rootId}/agent-models`). 읽기 풀만 쓴다.
    // 잠금: 읽기 역할에 그 표들의 SELECT 가 다 있을 때만 — 아니면 TS 에 남는다.
    let thread_models_read = {
        use harkroom_server::core::thread_models_read as tm;
        match write::missing_in(&state.pool, tm::THREAD_MODELS_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: thread models read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: thread models read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // s127 C — 스레드 결과 읽기(`GET /channels/{id}/threads/{rootId}/results`). 읽기 풀만 쓴다.
    // 잠금: 읽기 역할에 그 표들의 SELECT 가 다 있을 때만.
    let thread_results_read = {
        use harkroom_server::core::thread_results_read as tr;
        match write::missing_in(&state.pool, tr::THREAD_RESULTS_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: thread results read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: thread results read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 CF1 — 채널 파일 목록(`GET /channels/{id}/files`). 잠금: 읽기 역할 SELECT.
    let channel_files_on = {
        use harkroom_server::core::channel_files as cf;
        match write::missing_in(&state.pool, cf::CHANNEL_FILES_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: channel files core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: channel files core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 TP1 — `GET /threads/{rootId}/plan`. 잠금: 읽기 풀에 그 SELECT 가 다 있을 때만. 계획 쓰기는 언제나 TS.
    let thread_plan_read_on = {
        use harkroom_server::core::thread_plan_read as t;
        match write::missing_in(&state.pool, t::THREAD_PLAN_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: thread plan read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: thread plan read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // B1 — `GET /threads/{rootId}/work`(작업 나무 읽기). 잠금: 읽기 풀에 그 SELECT 가 다 있을 때만.
    // 다른 읽기 줄과 같다 — 권한이 없으면 줄만 닫고 뜨고, `HARKROOM_REQUIRE_GRANTS=1` 이면 기동을 거절한다.
    let work_read_on = {
        use harkroom_server::core::work as wk;
        match write::missing_in(&state.pool, wk::WORK_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: work read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: work read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // V9a — 작업 나무 읽기의 비용 칸(스위치 `HARKROOM_WORK_COST`). 읽기 풀에 합계 표(`work_cost`) SELECT 가 있을 때만 — 없어도 읽기 줄은 그대로 붙는다.
    if work_read_on {
        use harkroom_server::core::work as wk;
        match write::missing_in(&state.pool, wk::WORK_COST_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => wk::enable_cost(),
            Ok(m) => eprintln!("front: work cost off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: work cost off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // S5.4 RD1 — `GET /invites`·`GET /connectors`. 잠금: 읽기 풀에 그 SELECT 가 다 있을 때만. 리스·에이전트 목록은 언제나 TS(`/agent/config` 는 `agent_config_read.rs`).
    let misc_reads_on = {
        use harkroom_server::core::misc_reads as m;
        match write::missing_in(&state.pool, m::MISC_READS_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: misc reads core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: misc reads core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 CH3a — 핀 고정·해제·예약 글 만들기·취소. 잠금: 쓰기 풀에 그 권한이 다 있을 때만.
    let pins_sched = match &state.write {
        Some(w) => {
            use harkroom_server::core::channel_pins_sched as c;
            match write::missing_in(w, c::PINS_SCHED_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: pins/scheduled write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: pins/scheduled write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 CH4b-1 — DM 열기. 잠금: 쓰기 풀에 그 권한이 다 있을 때만.
    let dm_open = match &state.write {
        Some(w) => {
            use harkroom_server::core::dm_open as c;
            match write::missing_in(w, c::DM_OPEN_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: dm open core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: dm open core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // `POST /dms` 가 코어에 붙으면 같은 경로의 `GET /dms` 도 코어 라우터가 단다(읽기 표에서는 뺀다 — 두 라우터가 같은 경로를
    // fallback 과 함께 가지면 합칠 수 없다).
    let dm_core_on = dm_open.is_some();
    // S5.4 CH4a — 채널 만들기·고치기. 잠금: 쓰기 풀에 그 권한이 다 있을 때만.
    let channel_create_update = match &state.write {
        Some(w) => {
            use harkroom_server::core::channel_create_update as c;
            match write::missing_in(w, c::CREATE_UPDATE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: channel create/update core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: channel create/update core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 결정 3 — 채널 지우기. 잠금: 쓰기 풀에 그 권한이 다 있을 때, 그리고 첨부 저장소
    // (`ATTACHMENT_ROOT`)가 있을 때만 — 없으면 지운 채널의 파일이 고아로 남으므로 TS 에 남는다.
    let channel_delete = match &state.write {
        Some(w) => {
            use harkroom_server::core::attachment_store::LocalStorage;
            use harkroom_server::core::channel_delete as c;
            match (
                write::missing_in(w, c::DELETE_PRIVILEGES, &[]).await,
                LocalStorage::from_env(),
            ) {
                (Ok(m), Ok(Some(s))) if m.is_empty() => Some((w.clone(), s)),
                (Ok(m), Ok(Some(_))) => {
                    eprintln!("front: channel delete core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                (Ok(_), Ok(None)) => {
                    eprintln!("front: channel delete core off — ATTACHMENT_ROOT not set");
                    None
                }
                (Ok(_), Err(e)) => {
                    eprintln!("front: channel delete core off — attachment root ({e})");
                    None
                }
                (Err(e), _) => {
                    eprintln!(
                        "front: channel delete core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 결정 3 — 첨부 내려받기(`GET /attachments/{id}`). 잠금: 읽기 역할에 그 SELECT 가 다 있을 때,
    // 그리고 첨부 저장소(`ATTACHMENT_ROOT`)가 있을 때만 — 없으면 파일을 찾을 곳을 모르므로 TS 에 남는다.
    let attachment_download = {
        use harkroom_server::core::attachment_download as c;
        use harkroom_server::core::attachment_store::LocalStorage;
        match (
            write::missing_in(&state.pool, c::DOWNLOAD_PRIVILEGES, &[]).await,
            LocalStorage::from_env(),
        ) {
            (Ok(m), Ok(Some(s))) if m.is_empty() => Some(s),
            (Ok(m), Ok(Some(_))) => {
                eprintln!("front: attachment download core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                None
            }
            (Ok(_), Ok(None)) => {
                eprintln!("front: attachment download core off — ATTACHMENT_ROOT not set");
                None
            }
            (Ok(_), Err(e)) => {
                eprintln!("front: attachment download core off — attachment root ({e})");
                None
            }
            (Err(e), _) => {
                eprintln!(
                    "front: attachment download core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                None
            }
        }
    };
    // S5.4 — 아바타 읽기(`GET /accounts/{id}/avatar`·`…/avatar/source`). 잠금: 읽기 역할에
    // 그 SELECT 가 다 있을 때, 첨부 저장소(`ATTACHMENT_ROOT`)가 있을 때만 — 아니면 TS 에 남는다.
    let avatar_read = {
        use harkroom_server::core::attachment_store::LocalStorage;
        use harkroom_server::core::avatar_read as c;
        match (
            write::missing_in(&state.pool, c::AVATAR_READ_PRIVILEGES, &[]).await,
            LocalStorage::from_env(),
        ) {
            (Ok(m), Ok(Some(s))) if m.is_empty() => Some(s),
            (Ok(m), Ok(Some(_))) => {
                eprintln!("front: avatar read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                None
            }
            (Ok(_), Ok(None)) => {
                eprintln!("front: avatar read core off — ATTACHMENT_ROOT not set");
                None
            }
            (Ok(_), Err(e)) => {
                eprintln!("front: avatar read core off — attachment root ({e})");
                None
            }
            (Err(e), _) => {
                eprintln!(
                    "front: avatar read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                None
            }
        }
    };
    // S5.4 — `GET /workspace/icon`. 아바타 읽기(같은 저장소)가 켜졌고 아이콘 칸 권한이 있을 때만.
    let workspace_icon = match &avatar_read {
        Some(s) => match write::missing_in(
            &state.pool,
            harkroom_server::core::avatar_read::WORKSPACE_ICON_PRIVILEGES,
            &[],
        )
        .await
        {
            Ok(m) if m.is_empty() => Some(s.clone()),
            Ok(m) => {
                eprintln!("front: workspace icon core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                None
            }
            Err(e) => {
                eprintln!(
                    "front: workspace icon core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                None
            }
        },
        None => None,
    };
    // S5.4 — 아바타 걸기(`PUT /accounts/me/avatar`·`PUT /accounts/agents/{id}/avatar`). 잠금:
    // 쓰기 풀에 그 칸 권한이 다 있을 때, 아바타 읽기 코어가 켜졌을 때(같은 읽기 SELECT·같은 저장소)만 — 아니면 TS 에 남는다.
    // 래스터 그림은 코어가 TS 에 넘긴다(sharp 판정).
    let avatar_write = match (&state.write, &avatar_read) {
        (Some(w), Some(storage)) => {
            use harkroom_server::core::avatar_write as c;
            match write::missing_in(
                w,
                c::AVATAR_WRITE_PRIVILEGES,
                c::AVATAR_WRITE_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some((w.clone(), storage.clone())),
                Ok(m) => {
                    eprintln!("front: avatar write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: avatar write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 첨부 올리기(`POST /uploads`). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때,
    // 첨부 저장소(`ATTACHMENT_ROOT`)가 있을 때, `ATTACHMENT_MAX_BYTES` 를 읽을 수 있을 때만 — 아니면 TS 에 남는다.
    let attachment_upload = match &state.write {
        Some(w) => {
            use harkroom_server::core::attachment_store::LocalStorage;
            use harkroom_server::core::attachment_upload as c;
            match (
                write::missing_in(w, c::UPLOAD_PRIVILEGES, &[]).await,
                LocalStorage::from_env(),
                c::max_bytes_from_env(),
            ) {
                (Ok(m), _, _) if !m.is_empty() => {
                    eprintln!("front: attachment upload core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                (Ok(_), Ok(Some(s)), Some(max)) => Some((w.clone(), s, max)),
                (Ok(_), Ok(None), _) => {
                    eprintln!("front: attachment upload core off — ATTACHMENT_ROOT not set");
                    None
                }
                (Ok(_), Err(e), _) => {
                    eprintln!("front: attachment upload core off — attachment root ({e})");
                    None
                }
                (Ok(_), _, None) => {
                    eprintln!(
                        "front: attachment upload to TS — ATTACHMENT_MAX_BYTES unset or unreadable"
                    );
                    None
                }
                (Err(e), _, _) => {
                    eprintln!(
                        "front: attachment upload core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 에이전트 업로드의 비밀 값 검사(`core/leak_guard.rs`) — 권한·키 env 가 다 맞을 때만. 아니면 에이전트 업로드 줄은 켜지 않는다.
    // MCP `artifact.publish` 새 안 게시가 쓸 첨부 저장소 — 업로드 줄과 같은 잠금(권한·저장소·상한)을 지났을 때만.
    let artifact_storage = attachment_upload.as_ref().map(|(_, s, _)| s.clone());
    // `/mcp` 입장 확인은 키링이 없는 가드도 받는다 — 그 에이전트에게 걸린 비밀이 없으면 검사할 것이 없으므로 Rust 가 끝까지 답하고,
    // 걸린 비밀이 있으면 닫는다(`core/mcp/route.rs` `pre_admit`). 업로드는 지금처럼 키링이 있을 때만.
    // 가드는 첨부 저장소 env(`ATTACHMENT_ROOT`·`ATTACHMENT_MAX_BYTES`)와 무관하게 쓰기 풀에서 싣는다 — 예전에는 업로드 줄에 매달려 있어
    // 첨부 env 가 없는 앞단은 가드가 없었고, 그 `/mcp` 는 TS `/mcp/admit` 에 물었다. 그 물음이 없어진 뒤로는 모든 MCP 호출이 닫혔다.
    let leak_guard_any = match &state.write {
        Some(write) => {
            use harkroom_server::core::leak_guard as lg;
            match write::missing_in(write, &lg::privileges(), lg::LEAK_GUARD_SEQUENCES).await {
                Ok(m) if m.is_empty() => match lg::LeakGuard::load(write.clone()).await {
                    Ok(g) => {
                        if !g.is_on() {
                            eprintln!(
                                "front: leak guard has no matching secret key — agent uploads closed; mcp admits only agents without granted secrets"
                            );
                        }
                        Some(std::sync::Arc::new(g))
                    }
                    Err(e) => {
                        eprintln!(
                            "front: leak guard off (agent uploads and mcp admit closed) — secret keys: {e}"
                        );
                        None
                    }
                },
                Ok(m) => {
                    eprintln!(
                        "front: leak guard off (agent uploads and mcp admit closed) — missing privileges {m:?}"
                    );
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: leak guard off (agent uploads and mcp admit closed) — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    let agent_upload_leak = leak_guard_any.clone().filter(|g| g.is_on());
    // S5.4 CT1 — 채널에 팀 넣기(`POST /channels/{id}/teams/{teamId}/add`). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let channel_team_add = match &state.write {
        Some(w) => {
            use harkroom_server::core::channel_team_add as c;
            match write::missing_in(w, c::TEAM_ADD_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: channel team add core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: channel team add core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 CH3b — 자동 멘션 걸기·풀기·채널 문서 저장. 잠금: 쓰기 풀에 그 권한이 다 있을 때만.
    let auto_mention_doc = match &state.write {
        Some(w) => {
            use harkroom_server::core::channel_auto_mention_doc as c;
            match write::missing_in(w, c::AUTO_MENTION_DOC_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: auto-mention/doc write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: auto-mention/doc write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // P4-4 — 미리보기 두 줄(`POST /attachments/{id}/preview`·`GET /preview/{token}`). 잠금:
    // 읽기 풀에 가시성·아티팩트 칸 SELECT, 쓰기 풀에 서명 키 표 INSERT·SELECT, 첨부 저장소(`ATTACHMENT_ROOT`). 하나라도 없으면 TS.
    let attachment_preview = match &state.write {
        Some(w) => {
            use harkroom_server::core::attachment_preview as c;
            use harkroom_server::core::attachment_store::LocalStorage;
            match (
                write::missing_in(&state.pool, c::PREVIEW_READ_PRIVILEGES, &[]).await,
                write::missing_in(w, c::PREVIEW_WRITE_PRIVILEGES, &[]).await,
                LocalStorage::from_env(),
            ) {
                (Ok(r), Ok(m), Ok(Some(s))) if r.is_empty() && m.is_empty() => Some((w.clone(), s)),
                (Ok(r), Ok(m), Ok(Some(_))) => {
                    let mut all = r;
                    all.extend(m);
                    eprintln!("front: attachment preview core off — missing privileges {all:?}");
                    refuse_missing_grants(&all);
                    None
                }
                (Ok(_), Ok(_), Ok(None)) => {
                    eprintln!("front: attachment preview core off — ATTACHMENT_ROOT not set");
                    None
                }
                (Ok(_), Ok(_), Err(e)) => {
                    eprintln!("front: attachment preview core off — attachment root ({e})");
                    None
                }
                (Err(e), _, _) | (_, Err(e), _) => {
                    eprintln!(
                        "front: attachment preview core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 CH2 — 채널 읽음 상태 쓰기(`PUT /channels/{id}/read`·`/unread`). 잠금: 쓰기 풀에 그 칸 권한이 다 있을 때만.
    let channel_read_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::channel_read_write as c;
            match write::missing_in(w, c::CHANNEL_READ_WRITE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: channel read write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: channel read write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `GET /agent/pr-watches/due`. 만료 UPDATE(`expireWatches`)를 하므로 쓰기 풀에 [`PR_WATCH_DUE_PRIVILEGES`] 가 다 있을 때만.
    let pr_watch_due_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::pr_watch_due as t;
            match write::missing_in(w, t::PR_WATCH_DUE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: pr-watches due core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: pr-watches due core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `POST /agent/merge-approvals/peek`. 읽기만 — 두 겹 잠금(읽기 풀 SELECT).
    let merge_peek_on = {
        use harkroom_server::core::merge_approval_peek as t;
        match write::missing_in(&state.pool, t::MERGE_APPROVAL_PEEK_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: merge approval peek core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: merge approval peek core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // P4 — 위임 대기 줄 허락·거절(`POST /grants/{id}/approve`·`decline`). 쓰기 풀에 [`GRANT_DECIDE_PRIVILEGES`] 가 다 있을 때만.
    let grant_decide_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::grant_decide as t;
            match write::missing_in(w, t::GRANT_DECIDE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: grant decide core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: grant decide core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // MG1 — `POST /agent/review-verdicts`(검토 판정 적기). 스위치 `HARKROOM_MERGE_SCOPE` 가 off(기본)면 권한도 보지 않고
    // 길도 붙이지 않는다 — 꺼 둔 동안은 새 표 권한이 없어도 기동이 막히지 않는다.
    let review_verdict_write = match &state.write {
        Some(w)
            if harkroom_server::core::review_verdict::mode()
                != harkroom_server::core::review_verdict::Mode::Off =>
        {
            use harkroom_server::core::review_verdict as t;
            match write::missing_in(w, t::REVIEW_VERDICT_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: review verdicts off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: review verdicts off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // P4 — `POST /agent/pr-status-checks`(pr.status 읽기 허락). 쓰기 풀에 [`PR_STATUS_CHECKS_PRIVILEGES`] 가 다 있을 때만.
    let pr_status_checks_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::pr_status_checks as t;
            match write::missing_in(w, t::PR_STATUS_CHECKS_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: pr status checks core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: pr status checks core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `POST /agents/{id}/merge-denials/{denialId}/grant`. 쓰기 풀에 [`MERGE_DENIAL_GRANT_PRIVILEGES`] 가 다 있을 때만.
    let merge_denial_grant_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::merge_denial_grant as t;
            match write::missing_in(w, t::MERGE_DENIAL_GRANT_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: merge denial grant core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: merge denial grant core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `POST /agent/merge-results` 의 N1 관문(읽기). 쓰기 풀에 [`MERGE_RESULTS_PRIVILEGES`] 가 다 있을 때만 — 아니면 403/400 만.
    let merge_results_read = match &state.write {
        Some(w) => {
            use harkroom_server::core::merge_checks as t;
            match write::missing_in(w, t::MERGE_RESULTS_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: merge results gate off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: merge results gate off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `POST /agent/merge-checks` 의 이른 거절(`lease_invalid`·`bad_repo` + `repo.merge.denied` 감사). 쓰기 풀에 [`MERGE_CHECKS_DENY_PRIVILEGES`] 가 다 있을 때만.
    // 위임장 강제(옛 스위치 `HARKROOM_MANDATE_ENFORCE`)·위임 v2·백그라운드는 언제나 켬이라 여기서 알릴 스위치가 없다.
    {
        if std::env::var("ATTACHMENT_MAX_BYTES").is_err() {
            eprintln!("front: attachment upload to TS — ATTACHMENT_MAX_BYTES unset");
        }
        if matches!(
            harkroom_server::core::invite_mail::load_mail_config(|k| std::env::var(k).ok()),
            Ok(None)
        ) {
            eprintln!("front: invite mail off (409 mail_disabled) — mail env unset");
        }
    }
    let merge_checks_deny = match &state.write {
        Some(w) => {
            use harkroom_server::core::merge_checks as t;
            match write::missing_in(w, t::MERGE_CHECKS_DENY_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: merge checks deny off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: merge checks deny off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `POST /agent/merge-checks` 의 흔한 허락 길. 이른 거절이 켜졌고 [`MERGE_CHECKS_ALLOW_PRIVILEGES`] 까지 있을 때만.
    let merge_checks_allow = match &merge_checks_deny {
        Some(w) => {
            use harkroom_server::core::merge_checks as t;
            match write::missing_in(w, t::MERGE_CHECKS_ALLOW_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: merge checks allow off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: merge checks allow off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // S5.4 — `POST /agent/merge-checks` 의 `not_granted` 거절(카드용 `merge_denial`·`denialId`). 허락 길이 켜졌고 [`MERGE_CHECKS_CARD_PRIVILEGES`] 까지 있을 때만.
    let merge_checks_card = match &merge_checks_allow {
        Some(w) => {
            use harkroom_server::core::merge_checks as t;
            match write::missing_in(w, t::MERGE_CHECKS_CARD_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: merge checks card off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: merge checks card off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // S5.4 15a — 임대에 위임장이 있을 때 `mandate.shadow` 의 `findLine` 을 Rust 가 돈다. 허락 길이 켜졌고
    // [`MANDATE_PRIVILEGES`] 까지 있을 때만 — 없으면 위임장 있는 임대는 지금처럼 TS 로 넘긴다.
    let merge_checks_mandate = match &merge_checks_allow {
        Some(w) => {
            use harkroom_server::core::mandate_line_match as t;
            match write::missing_in(w, t::MERGE_CHECKS_MANDATE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: merge checks mandate shadow off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: merge checks mandate shadow off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        None => false,
    };
    // S5.5 a — 위임 스위치가 켜졌을 때의 판정(`consumeLine`·`no_mandate_line` 카드)도 Rust 가 답한다. 그림자 권한·카드 권한에 더해
    // [`MERGE_CHECKS_ENFORCE_PRIVILEGES`](`mandate_line.used_count` UPDATE)까지 있을 때만 — 없으면 스위치가 켜진 판정은 TS 로 넘긴다.
    let merge_checks_enforce = match (&merge_checks_card, merge_checks_mandate) {
        (Some(w), true) => {
            use harkroom_server::core::mandate_line_match as t;
            match write::missing_in(w, t::MERGE_CHECKS_ENFORCE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: merge checks mandate enforce off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: merge checks mandate enforce off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        _ => false,
    };
    // S5.4 — `POST /agent/api-checks` 의 임대 거절(`lease_invalid` + `api.call.denied` 감사). 쓰기 풀에 [`API_CHECKS_DENY_PRIVILEGES`] 가 다 있을 때만.
    let api_checks_deny = match &state.write {
        Some(w) => {
            use harkroom_server::core::api_checks as t;
            match write::missing_in(w, t::API_CHECKS_DENY_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: api checks deny off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: api checks deny off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `POST /agent/api-checks` 의 임대가 유효한 본체(authKind none 의 허락·카드 없는 거절). 거절 풀에 [`API_CHECKS_ALLOW_PRIVILEGES`] 까지 있을 때만.
    let api_checks_allow = match &api_checks_deny {
        Some(w) => {
            use harkroom_server::core::api_checks as t;
            match write::missing_in(w, t::API_CHECKS_ALLOW_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: api checks allow off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: api checks allow off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        None => false,
    };
    // S5.4 — `POST /agent/api-checks` 의 이미 선 막힘 카드 갱신. 거절 풀에 [`API_CHECKS_BUMP_PRIVILEGES`] 까지 있을 때만.
    let api_checks_bump = match (&api_checks_deny, api_checks_allow) {
        (Some(w), true) => {
            use harkroom_server::core::api_checks as t;
            match write::missing_in(w, t::API_CHECKS_BUMP_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: api checks card bump off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: api checks card bump off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        _ => false,
    };
    // S5.4 — `POST /agent/api-checks` 의 비밀을 여는 연결. 본체가 켜져 있고 [`API_CHECKS_SECRET_PRIVILEGES`] 가 다 있고
    // 키 상태를 읽었을 때만. env 키가 없으면 TS 몫. 키를 읽었는데 키링이 없거나 어긋나면 Rust 가
    // `no_secret`·409 `secret_key_mismatch` 로 답한다(S5.5 b).
    let api_checks_secret = match (&api_checks_deny, api_checks_allow) {
        (Some(w), true) => {
            use harkroom_server::core::api_checks as t;
            match write::missing_in(w, t::API_CHECKS_SECRET_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => match t::load_secret_opener(w).await {
                    Ok(None) => {
                        eprintln!("front: api checks secret off — no key env");
                        None
                    }
                    Ok(Some(k)) => {
                        if let t::SecretKey::Off { mismatch } = &k {
                            eprintln!(
                                "front: api checks secret — no matching secret key (mismatch: {mismatch}); answering no_secret"
                            );
                        }
                        Some(k)
                    }
                    Err(e) => {
                        eprintln!("front: api checks secret off — {e}");
                        None
                    }
                },
                Ok(m) => {
                    eprintln!("front: api checks secret off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: api checks secret off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `POST /agent/merge-closed`. 쓰기 풀에 [`MERGE_CLOSED_PRIVILEGES`] 가 다 있을 때만.
    let merge_closed_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::merge_closed as t;
            match write::missing_in(w, t::MERGE_CLOSED_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: merge closed core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: merge closed core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // `POST /agent/pushes` — push 와 시킨 일의 기록(299). 권한이 모자라면 기록만 꺼진다(push 는 그대로 된다).
    let work_push_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::work_push as t;
            match write::missing_in(w, t::WORK_PUSH_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: work push record off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: work push record off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 되돌리기 어려운 명령의 기록 — 임대를 읽지 못하면 이 기록만 꺼진다(명령은 그대로 돈다).
    let command_look_on = {
        use harkroom_server::core::command_look as t;
        match write::missing_in(&state.pool, t::LOOK_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: command look record off — missing privileges {m:?}");
                false
            }
            Err(e) => {
                eprintln!(
                    "front: command look record off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 — `GET /link-previews`. 같은 두 겹 잠금(읽기 풀 칸 SELECT). 만료된 행은 TS 로 넘긴다(재가져오기).
    let link_preview_read_on = {
        use harkroom_server::core::link_preview_read as t;
        match write::missing_in(&state.pool, t::LINK_PREVIEW_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: link preview read core off — missing privileges {m:?}");
                false
            }
            Err(e) => {
                eprintln!(
                    "front: link preview read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.5 — `GET /collab/proposals`. 같은 두 겹 잠금(읽기 풀 SELECT).
    let collab_read_on = {
        use harkroom_server::core::collab_read as t;
        match write::missing_in(&state.pool, t::COLLAB_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: collab read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: collab read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 — `GET /agent-wakes`. 같은 두 겹 잠금(읽기 풀 SELECT).
    let agent_wakes_read_on = {
        use harkroom_server::core::agent_wakes_read as t;
        match write::missing_in(&state.pool, t::AGENT_WAKES_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: agent wakes read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: agent wakes read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // R1 — `GET /threads/{rootId}/turns`(스레드에서 도는 턴). 같은 두 겹 잠금(읽기 풀 SELECT).
    let thread_turns_read_on = {
        use harkroom_server::core::thread_turns as t;
        match write::missing_in(&state.pool, t::THREAD_TURNS_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: thread turns read core off — missing privileges {m:?}");
                false
            }
            Err(e) => {
                eprintln!(
                    "front: thread turns read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // `GET /threads/{rootId}/progress`·`GET /channels/{channelId}/progress`(처음 요청한 스레드의 진행) — 읽기 풀 SELECT 가 다 있을 때만. 켜고 끄는 것은 스위치 `HARKROOM_THREAD_PROGRESS`.
    let thread_progress_read_on = {
        use harkroom_server::core::thread_progress as t;
        match write::missing_in(&state.pool, t::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: thread progress read core off — missing privileges {m:?}");
                false
            }
            Err(e) => {
                eprintln!(
                    "front: thread progress read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 AG1 — `GET /agent/merge-grants`·`/agent/api-grants`·`/agent/thread-model`. 잠금:
    // 읽기 풀에 그 SELECT 가 다 있을 때만. `/agent/pr-watches/due` 는 만료 UPDATE 가 있어 쓰기 풀로 따로 켠다(`pr_watch_due_write`).
    let agent_grants_read_on = {
        use harkroom_server::core::agent_grants_read as t;
        match write::missing_in(&state.pool, t::AGENT_GRANTS_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: agent grants read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: agent grants read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 AC2 — `GET /accounts/agents/{id}/memory`·`…/memory/{slug}/revisions`·`…/background/runs/{runId}`. 잠금: 읽기 풀에 그 SELECT 가 다 있을 때만. `…/background`(목록)도 함께. 정리 후보는 `agent_memory_audit_read`, 기억 쓰기는 `agent_memory_write`.
    let agent_memory_read_on = {
        use harkroom_server::core::agent_memory_read as t;
        match write::missing_in(&state.pool, t::AGENT_MEMORY_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: agent memory read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: agent memory read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 — 자기 비밀번호 바꾸기(`POST /auth/password`). 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS 에 남는다.
    let auth_password_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::auth_password as a;
            match write::missing_in(w, a::AUTH_PASSWORD_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: auth password core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: auth password core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 재설정 코드 발급(`POST /accounts/{id}/password-reset-code`). 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS 에 남는다.
    let account_reset_code_issue_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::account_reset_code_issue as a;
            match write::missing_in(w, a::ACCOUNT_RESET_CODE_ISSUE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!(
                        "front: account reset code issue core off — missing privileges {m:?}"
                    );
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: account reset code issue core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // P4 — 부를 사람·대리 호출자 명단(`PUT|DELETE /accounts/agents/{id}/invokers|delegates/…`). 권한이 다 있을 때만.
    let agent_invokers_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::agent_invokers as a;
            match write::missing_in(w, a::AGENT_INVOKERS_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: agent invokers core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: agent invokers core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 역할 바꾸기(`PUT /accounts/{id}/role`). 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS 에 남는다.
    let account_role_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::account_role as a;
            match write::missing_in(w, a::ACCOUNT_ROLE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: account role core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: account role core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — grant 주기(`PUT /accounts/{id}/grants`, api.call·tool.allow 는 안에서 TS 로). 쓰기 풀에 그 권한이 다 있을 때만.
    let account_grant_give_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::account_grant_give as a;
            match write::missing_in(w, a::ACCOUNT_GRANT_GIVE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: account grant give core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: account grant give core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 자동화 글의 글쓴이(331) — 권한이 없으면 글은 늘 주인 이름으로 나가고, 에이전트는 자동화를 바로 고치지 못한다.
    if let Some(w) = &state.write {
        use harkroom_server::core::{
            automation_create, automation_delete, automation_edit, automation_patch,
            automation_speaker, perm_card,
        };
        let needed = [
            automation_speaker::PRIVILEGES,
            automation_create::AUTOMATION_CREATE_PRIVILEGES,
            automation_patch::AUTOMATION_PATCH_PRIVILEGES,
            automation_delete::AUTOMATION_DELETE_PRIVILEGES,
            automation_edit::AUTOMATION_EDIT_PRIVILEGES,
            perm_card::PERM_CARD_PRIVILEGES,
        ]
        .concat();
        match write::missing_in(w, &needed, &[]).await {
            Ok(m) if m.is_empty() => automation_speaker::enable(),
            Ok(m) => eprintln!("front: automation speaker off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: automation speaker off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 에이전트가 스킬을 바로 만들고 고치는 길과 이전 판(332) — 권한이 없으면 그 변경만 거절되고 제안은 이전 판 없이 된다.
    if let Some(w) = &state.write {
        use harkroom_server::core::setting_skill;
        match write::missing_in(w, setting_skill::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => setting_skill::enable(),
            Ok(m) => eprintln!("front: skill changes off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: skill changes off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 설정을 바꿔도 되는 에이전트의 지정(324) — 표·권한이 없으면 줄을 붙이지 않고, 스위치 `HARKROOM_SETTING_CHANGE` 를 켜도 모든 변경이 거절된다.
    let setting_delegate_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::{auth_work_shadow, setting_delegate};
            let needed = [
                setting_delegate::PRIVILEGES,
                auth_work_shadow::SHADOW_PRIVILEGES,
            ]
            .concat();
            match write::missing_in(w, &needed, &[]).await {
                Ok(m) if m.is_empty() => {
                    setting_delegate::enable();
                    // 바꾸는 도구 — 권한이 빠지면 지정·판정은 두고 도구만 닫는다.
                    use harkroom_server::core::{
                        agent_create, channel_members, grant_keep, setting_apply, setting_pool,
                    };
                    let needed = [
                        setting_apply::PRIVILEGES,
                        setting_pool::PRIVILEGES,
                        agent_create::AGENT_CREATE_PRIVILEGES,
                        agent_create::AGENT_PATCH_PRIVILEGES,
                        agent_create::AGENT_RENAME_PRIVILEGES,
                        channel_members::MEMBER_PRIVILEGES,
                        grant_keep::KEEP_PRIVILEGES,
                    ]
                    .concat();
                    let seqs = agent_create::AGENT_RENAME_SEQUENCE_PRIVILEGES;
                    match write::missing_in(w, &needed, seqs).await {
                        Ok(m) if m.is_empty() => harkroom_server::core::mcp::settings::enable(),
                        Ok(m) => {
                            eprintln!("front: settings tools off — missing privileges {m:?}")
                        }
                        Err(e) => eprintln!(
                            "front: settings tools off — privilege check failed ({})",
                            db_trace::kind(&e)
                        ),
                    }
                    Some(w.clone())
                }
                Ok(m) => {
                    eprintln!("front: setting delegate not ready — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: setting delegate not ready — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // S5.4 — grant 거두기(`DELETE /accounts/{id}/grants/{capability}`). 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS 에 남는다.
    let account_grant_revoke_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::account_grant_revoke as a;
            match write::missing_in(w, a::ACCOUNT_GRANT_REVOKE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: account grant revoke core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: account grant revoke core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 재설정 코드 거두기(`DELETE /accounts/{id}/password-reset-code`). 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS 에 남는다.
    let account_reset_code_revoke_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::account_reset_code_revoke as a;
            match write::missing_in(w, a::ACCOUNT_RESET_CODE_REVOKE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!(
                        "front: account reset code revoke core off — missing privileges {m:?}"
                    );
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: account reset code revoke core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // P4-5 — 사람 계정 지우기(`DELETE /accounts/me`). 첨부 저장소·쓰기 풀 권한이 다 있을 때만.
    // 오퍼레이터 코어 블록 안에서만 붙인다(허브를 같이 써야 소켓을 끊는다) — 없으면 그 자리에 안전판(503)이 선다.
    let account_delete_write = match (&state.write, &avatar_read) {
        (Some(w), Some(storage)) => {
            use harkroom_server::core::account_delete as a;
            match write::missing_in(w, a::ACCOUNT_DELETE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some((w.clone(), storage.clone())),
                Ok(m) => {
                    eprintln!("front: account delete core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: account delete core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 에이전트 지우기(`DELETE /accounts/agents/{id}`). 잠금: 첨부 저장소, 쓰기 풀에 그 권한이 다 있을 때만.
    let agent_delete_write = match (&state.write, &avatar_read) {
        (Some(w), Some(storage)) => {
            use harkroom_server::core::agent_delete as a;
            match write::missing_in(w, a::AGENT_DELETE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some((w.clone(), storage.clone())),
                Ok(m) => {
                    eprintln!("front: agent delete core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: agent delete core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 에이전트의 역할(342) — 적기만 한다. 표·권한이 없으면 줄을 붙이지 않는다.
    let agent_role_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::agent_role;
            match write::missing_in(w, agent_role::PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: agent roles off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: agent roles off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // 이미 적힌 값을 사람이 가리는 길 — 권한이 없으면 기록은 읽히고 가리기만 `withhold_unavailable` 이다.
    if let Some(w) = &setting_delegate_write {
        use harkroom_server::core::setting_log;
        match write::missing_in(w, setting_log::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => setting_log::enable(),
            Ok(m) => eprintln!("front: setting record withhold off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: setting record withhold off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 설정 변경의 승인 카드(328) — 표·권한이 다 있을 때만. 없으면 승인이 필요한 변경은 카드 없이 거절된다.
    let setting_card_storage = match (&setting_delegate_write, &agent_delete_write) {
        (Some(w), Some((_, storage))) => {
            use harkroom_server::core::{decide_approve, permission_card, setting_card};
            let needed = [
                setting_card::PRIVILEGES,
                permission_card::REQUEST_WRITE_PRIVILEGES,
                permission_card::LINK_PUSH_PRIVILEGES,
                decide_approve::APPROVE_PRIVILEGES,
            ]
            .concat();
            match write::missing_in(w, &needed, &[]).await {
                Ok(m) if m.is_empty() => Some(storage.clone()),
                Ok(m) => {
                    eprintln!("front: setting approval cards off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: setting approval cards off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 사람 카드로 스위치를 바꾸는 길(353) — 장치 env 가 켜져 있고 권한이 다 있을 때만. 없으면 청하기가 거절되고 스위치 읽기는 그대로다.
    if harkroom_server::core::switch_card::device_on() {
        use harkroom_server::core::switch_card;
        let (tables, sequences) = switch_card::needed();
        match &state.write {
            None => eprintln!("front: switch cards off — no write pool"),
            Some(w) => match write::missing_in(w, &tables, &sequences).await {
                Ok(m) if m.is_empty() => {
                    switch_card::enable();
                    eprintln!(
                        "front: switch cards {}",
                        if switch_card::open() {
                            "on"
                        } else {
                            "waiting — canary rows cannot be read yet"
                        }
                    );
                }
                Ok(m) => eprintln!("front: switch cards off — missing privileges {m:?}"),
                Err(e) => eprintln!(
                    "front: switch cards off — privilege check failed ({})",
                    db_trace::kind(&e)
                ),
            },
        }
    }
    // 하네스 통과 기록을 적는 사람 카드(356) — 장치 env 가 켜져 있고 권한이 다 있을 때만. 없으면 청하기가 거절될 뿐이다.
    if harkroom_server::core::harness_pass::device_on() {
        use harkroom_server::core::harness_pass;
        let (tables, sequences) = harness_pass::needed();
        match &state.write {
            None => eprintln!("front: harness pass cards off — no write pool"),
            Some(w) => match write::missing_in(w, &tables, &sequences).await {
                Ok(m) if m.is_empty() => {
                    harness_pass::enable();
                    eprintln!("front: harness pass cards on");
                }
                Ok(m) => eprintln!("front: harness pass cards off — missing privileges {m:?}"),
                Err(e) => eprintln!(
                    "front: harness pass cards off — privilege check failed ({})",
                    db_trace::kind(&e)
                ),
            },
        }
    }
    // S5.4 — 에이전트 고치기(PATCH) 성공 길(설정·스위치 칸만). 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS.
    let agent_patch_write = match &state.write {
        Some(w) => match write::missing_in(
            w,
            harkroom_server::core::agent_create::AGENT_PATCH_PRIVILEGES,
            &[],
        )
        .await
        {
            Ok(m) if m.is_empty() => Some(w.clone()),
            Ok(m) => {
                eprintln!("front: agent patch core write off — missing privileges {m:?}");
                None
            }
            Err(e) => {
                eprintln!(
                    "front: agent patch core write off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                None
            }
        },
        None => None,
    };
    // S5.4 — 에이전트 PATCH 의 이름 바꾸기(`handle`). 패치 쓰기가 켜졌고 이름 권한도 다 있을 때만 — 아니면 TS.
    let agent_patch_rename = match &agent_patch_write {
        Some(w) => match write::missing_in(
            w,
            harkroom_server::core::agent_create::AGENT_RENAME_PRIVILEGES,
            harkroom_server::core::agent_create::AGENT_RENAME_SEQUENCE_PRIVILEGES,
        )
        .await
        {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: agent rename core write off — missing privileges {m:?}");
                false
            }
            Err(e) => {
                eprintln!("front: agent rename core write off — privilege check failed ({e})");
                false
            }
        },
        None => false,
    };
    let agent_patch_disable = match &agent_patch_write {
        Some(w) => match write::missing_in(
            w,
            harkroom_server::core::agent_create::AGENT_DISABLE_PRIVILEGES,
            &[],
        )
        .await
        {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: agent disable core write off — missing privileges {m:?}");
                false
            }
            Err(e) => {
                eprintln!("front: agent disable core write off — privilege check failed ({e})");
                false
            }
        },
        None => false,
    };
    // 에이전트 PATCH 의 `codexSandbox`(migration 257). 칸 권한이 없으면 그 칸을 담은 PATCH 만 503.
    let agent_patch_codex_sandbox = match &agent_patch_write {
        Some(w) => match write::missing_in(
            w,
            harkroom_server::core::agent_create::AGENT_CODEX_SANDBOX_PRIVILEGES,
            &[],
        )
        .await
        {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: agent codexSandbox write off — missing privileges {m:?}");
                false
            }
            Err(e) => {
                eprintln!("front: agent codexSandbox write off — privilege check failed ({e})");
                false
            }
        },
        None => false,
    };
    // S5.4 — 에이전트 만들기 성공 길. 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 판정만 Rust, 생성은 TS.
    let agent_create_write = match &state.write {
        Some(w) => match write::missing_in(
            w,
            harkroom_server::core::agent_create::AGENT_CREATE_PRIVILEGES,
            &[],
        )
        .await
        {
            Ok(m) if m.is_empty() => Some(w.clone()),
            Ok(m) => {
                eprintln!("front: agent create core write off — missing privileges {m:?}");
                None
            }
            Err(e) => {
                eprintln!(
                    "front: agent create core write off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                None
            }
        },
        None => None,
    };
    // S5.4 — 기억 정리 후보(`GET /accounts/agents/{id}/memory/audit`). 잠금: 읽기 풀에 그 SELECT 가 다 있을 때만.
    let agent_memory_audit_read_on = {
        use harkroom_server::core::agent_memory_audit_read as t;
        match write::missing_in(&state.pool, t::AGENT_MEMORY_AUDIT_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: agent memory audit read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: agent memory audit read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 — 로그인 ID 읽기(`GET /accounts/login-ids`). 쓰기 풀에 감사 INSERT 가 있을 때만 — 아니면 TS 에 남는다.
    let account_login_ids_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::account_login_ids as a;
            match write::missing_in(w, a::ACCOUNT_LOGIN_IDS_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: account login ids core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: account login ids core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // X5a — 에이전트 하네스 집합 읽기(`GET /accounts/agents/{id}/harnesses`, migration 244 — H9 로 PUT 걷음). 쓰기 풀에 그 권한이 다 있을 때만.
    let agent_harness_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::agent_harness as a;
            match write::missing_in(w, a::AGENT_HARNESS_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: agent harness set core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: agent harness set core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 보관소 잠그기(`DELETE /auth/step-up`). 쓰기 풀에 세션의 창 칸 UPDATE 가 있을 때만 — 아니면 TS 에 남는다.
    let step_up_end_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::step_up_end as a;
            match write::missing_in(w, a::STEP_UP_END_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: step-up end core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: step-up end core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 로그인(`POST /auth/login`). 쓰기 풀에 계정 조회·세션 INSERT·감사 INSERT 칸 권한이 있을 때만 — 아니면 TS 에 남는다.
    // 리밋 키(`login:*`·`loginAccountIp:*`·`loginAccount:*`)는 이 경로만 쓰므로 통째로 Rust 리미터로 옮겨 간다.
    let auth_login_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::auth_login as a;
            match write::missing_in(w, a::AUTH_LOGIN_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: auth login core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: auth login core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 가입 표면 셋(`POST /bootstrap`·`/claim`·`/auth/register`). 셋이 `signup:{ip}` 리밋 키를 나눠 쓰므로 권한 하나로 묶어
    // 셋을 같이 옮기거나 셋 다 TS 에 남긴다 — 일부만 옮기면 두 리미터가 따로 세어 한도가 두 배가 된다.
    let auth_signup_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::auth_signup as a;
            match write::missing_in(w, a::AUTH_SIGNUP_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: auth signup core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: auth signup core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 재설정 코드 쓰기(`POST /auth/password-reset`). 권한이 있을 때만 — 아니면 TS 에 남는다.
    // 리밋 키 `passwordReset:*`(주소·로그인 ID 둘 다)는 이 경로만 쓰므로 통째로 Rust 리미터로 옮겨 간다.
    let password_reset_use_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::password_reset_use as a;
            match write::missing_in(w, a::PASSWORD_RESET_USE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: password reset core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: password reset core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 보관소 잠금 해제(`POST /auth/step-up`). 쓰기 풀에 계정 해시 SELECT·세션 창 UPDATE·감사 INSERT 칸 권한이 있을 때만 — 아니면 TS 에 남는다.
    let step_up_open_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::step_up_open as a;
            match write::missing_in(w, a::STEP_UP_OPEN_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: step-up open core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: step-up open core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — 계정 권한 목록 읽기(`GET /accounts/{id}/grants`). 읽기 풀에 SELECT 가 있을 때만 — 아니면 TS 에 남는다.
    let account_grants_read_on = {
        use harkroom_server::core::account_grants_read as t;
        match write::missing_in(&state.pool, t::ACCOUNT_GRANTS_READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: account grants read core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: account grants read core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // S5.4 MS1 — 저장한 글 다섯 줄(`GET /saved`·`/saved/summary`, `PUT`·`PATCH`·`DELETE /saved/{messageId}`). 두 겹 잠금:
    // 읽기 풀·쓰기 풀에 그 권한이 다 있을 때만 — 아니면 다섯 줄 모두 TS 에 남는다.
    let saved_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::saved as sv;
            let r = async {
                let mut m =
                    write::missing_in(w, sv::SAVED_PRIVILEGES, sv::SAVED_SEQUENCE_PRIVILEGES)
                        .await?;
                m.extend(write::missing_in(&state.pool, sv::SAVED_READ_PRIVILEGES, &[]).await?);
                Ok::<_, sqlx::Error>(m)
            }
            .await;
            match r {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: saved messages core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: saved messages core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C3b-2b-2 — MCP `message.askBundle` 있던 묶음에 줄 더하기. 잠금: 묶음 푸시까지 그 권한이 다 있을 때만.
    let bundle_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::ask_bundle_add as b;
            match write::missing_in(
                w,
                b::ASK_BUNDLE_ADD_PRIVILEGES,
                b::ASK_BUNDLE_ADD_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: ask bundle add core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: ask bundle add core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C4b — MCP `delegation.close` 의 쓰기(`writes::DELEGATION_CLOSE_PRIVILEGES`). 다 있을 때만 — 아니면 그 도구는 TS 가 답한다.
    let mcp_deleg_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::mcp::writes as mw;
            match write::missing_in(w, mw::DELEGATION_CLOSE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => {
                    // 닫은 턴 적기(322) — 없으면 그 칸만 빈다.
                    match write::missing_in(w, mw::CLOSED_LEASE_PRIVILEGES, &[]).await {
                        Ok(m) if m.is_empty() => {}
                        Ok(m) => eprintln!(
                            "front: mcp delegation.close (closing turn) off — missing privileges {m:?}"
                        ),
                        Err(e) => eprintln!(
                            "front: mcp delegation.close (closing turn) unknown — privilege check failed ({})",
                            db_trace::kind(&e)
                        ),
                    }
                    Some(w.clone())
                }
                Ok(m) => {
                    eprintln!("front: mcp delegation.close off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp delegation.close off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // V5 — 보고 「받음」 닫힘(`core::report_ack`)은 `delegation.close` 와 같은 칸을 쓴다. 그 권한이 다 있을 때만 닫는 풀을 준다 —
    // 없으면 스위치가 켜져 있어도 닫지 않고 측정만 남긴다.
    if let Some(w) = &mcp_deleg_write {
        harkroom_server::core::report_ack::enable(w.clone());
    }
    // S5.4 — MCP `inbox.poll` 의 `version` 기록(TS `recordRunnerVersion`). 쓰기 풀에 `RUNNER_VERSION_PRIVILEGES` 가 다 있을 때만 — 아니면 TS.
    let runner_version_write = match &state.write {
        Some(w) => {
            match write::missing_in(
                w,
                harkroom_server::core::mcp::inbox_poll::RUNNER_VERSION_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp inbox.poll version off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp inbox.poll version off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 기기마다의 러너 버전(migration 292) — 쓰기 풀에 `RUNNER_DEVICE_PRIVILEGES` 가 다 있을 때만. 없으면 화면이 「버전 모름」이다.
    let runner_device_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::runner_device as a;
            match write::missing_in(w, a::RUNNER_DEVICE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: runner device versions off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: runner device versions off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — MCP `inbox.poll` 의 `lease` 임대(TS `leaseInboxEntries`). 쓰기 풀에 `INBOX_LEASE_PRIVILEGES` 가 다 있을 때만 — 아니면 TS.
    let inbox_lease_write = match &state.write {
        Some(w) => {
            match write::missing_in(
                w,
                harkroom_server::core::mcp::inbox_poll::INBOX_LEASE_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp inbox.poll lease off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp inbox.poll lease off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // P6-1 — MCP `inbox.poll` 의 옛 러너 접기·종료 요청 수령(TS `fetchUnread`·`readAgentStop`). 쓰기 풀에 `INBOX_POLL_WRITE_PRIVILEGES` 가 다 있을 때만 — 아니면 TS.
    let inbox_poll_write = match &state.write {
        Some(w) => {
            match write::missing_in(
                w,
                harkroom_server::core::mcp::inbox_poll::INBOX_POLL_WRITE_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp inbox.poll fold/stop-ack off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp inbox.poll fold/stop-ack off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C4b B1a — MCP 기억 쓰기(memory.get·recalled·lease·archive·unarchive). 쓰기 풀에 그 권한이 다 있을 때만.
    let mem_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::mcp::mem_writes as m;
            match write::missing_in(
                w,
                m::MEMORY_WRITE_PRIVILEGES,
                m::MEMORY_WRITE_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp memory writes off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp memory writes off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C4b B1b — MCP 기억 본문 쓰기(memory.set·merge·restore). B1a 풀이 섰고 쓰기 풀에 `MEMORY_BODY_PRIVILEGES` 도 다 있을 때만.
    let mem_body_write = match &mem_write {
        Some(w) => {
            use harkroom_server::core::mcp::mem_body as b;
            match write::missing_in(w, b::MEMORY_BODY_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: mcp memory body writes off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp memory body writes off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // S5.4 AC3 — 사람이 에이전트 기억을 고치는 다섯 줄과 백그라운드 켜고 끄기. 기억 읽기 줄과 MCP 기억 본문 쓰기 풀이 섰고
    // 쓰기 풀에 `AGENT_MEMORY_WRITE_PRIVILEGES` 도 다 있을 때만 — 아니면 여섯 줄 모두 TS 에 남는다(fail-closed).
    let agent_memory_write = match (&mem_body_write, agent_memory_read_on) {
        (Some(w), true) => {
            use harkroom_server::core::agent_memory_write as a;
            match write::missing_in(w, a::AGENT_MEMORY_WRITE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: agent memory write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: agent memory write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.5 — 회차 되돌리기(`POST …/background/runs/{runId}/revert`). 기억 쓰기 줄이 섰고 쓰기 풀에 `BG_REVERT_PRIVILEGES` 도
    // 다 있을 때만 — 아니면 그 한 줄만 TS 에 남는다(나머지 여섯 줄은 그대로).
    let memory_cleanup_settings = match &agent_memory_write {
        Some(w) => {
            use harkroom_server::core::agent_memory_write as a;
            match write::missing_in(w, a::MEMORY_CLEANUP_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: memory cleanup settings off — missing privileges {m:?}");
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: memory cleanup settings off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        None => false,
    };
    let bg_revert = match &agent_memory_write {
        Some(w) => {
            use harkroom_server::core::agent_memory_write as a;
            match write::missing_in(w, a::BG_REVERT_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: background revert to TS — missing privileges {m:?}");
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: background revert to TS — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        None => false,
    };
    // C3b-1 — 선택 카드 답하기·닫기. 잠금: 쓰기 풀에 `ASK_PRIVILEGES` 가 다 있을 때만.
    // C4b B2-1 — MCP `thread.note`. 잠금: 쓰기 풀에 `THREAD_NOTE_PRIVILEGES` 가 다 있을 때만.
    let note_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::mcp::note as n;
            match write::missing_in(w, n::THREAD_NOTE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => {
                    // P2a D1 — 작업 메모(마이그 250 표). 권한이 없으면 작업 범위만 꺼지고 메모는 스레드 단위로 돈다.
                    match write::missing_in(w, n::WORK_NOTE_PRIVILEGES, &[]).await {
                        Ok(wm) if wm.is_empty() => n::enable_work_note(),
                        Ok(wm) => eprintln!(
                            "front: work-scoped thread note off — missing privileges {wm:?}"
                        ),
                        Err(_) => {
                            eprintln!("front: work-scoped thread note off — privilege check failed")
                        }
                    }
                    // 시킨 사람별 메모(마이그 289 표). 권한이 없으면 그 턴들의 메모만 닫힌다.
                    match write::missing_in(w, n::TURN_NOTE_PRIVILEGES, &[]).await {
                        Ok(tm) if tm.is_empty() => n::enable_turn_note(),
                        Ok(tm) => {
                            eprintln!(
                                "front: per-asker thread note off — missing privileges {tm:?}"
                            )
                        }
                        Err(_) => {
                            eprintln!("front: per-asker thread note off — privilege check failed")
                        }
                    }
                    Some(w.clone())
                }
                Ok(m) => {
                    eprintln!("front: thread note core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread note core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // EC5 — MCP `thread.decision` 쓰기. 잠금: 쓰기 풀에 `THREAD_DECISION_PRIVILEGES` 가 다 있을 때만(없으면 읽기만 된다).
    let decision_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::mcp::thread_decision as d;
            match write::missing_in(w, d::THREAD_DECISION_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: thread decision writes off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread decision writes off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 요지판 — `message.report` 의 `facts` 칸 쓰기. 잠금: 쓰기 풀에 `THREAD_FACT_PRIVILEGES` 가 다 있을 때만(없으면 그 줄만 `unavailable`).
    let fact_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::mcp::thread_fact as f;
            match write::missing_in(w, f::THREAD_FACT_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: thread fact writes off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread fact writes off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C7b — MCP `thread.continue`(스레드 이어 가기). 잠금: 쓰기 풀에 `THREAD_CONTINUATION_PRIVILEGES` 가 다 있을 때만(없으면 `unavailable`).
    let continuation_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::mcp::thread_chain as tc;
            match write::missing_in(w, tc::THREAD_CONTINUATION_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: thread continuation writes off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread continuation writes off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C8 — 사람의 이음 풀기(`DELETE /threads/{rootId}/continuation`). **선택 권한**: 없으면 풀기만 `unavailable`(기동은 막지 않는다).
    let continuation_unlink = match (&state.write, &continuation_write) {
        (Some(w), Some(_)) => {
            use harkroom_server::core::thread_continuation as tcn;
            match write::missing_in(w, tcn::THREAD_CONTINUATION_UNLINK_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: thread continuation unlink off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread continuation unlink off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 스레드 자동 제목 2단계 — MCP `thread.title`·사람 `PUT/DELETE /threads/{rootId}/title`. 잠금: 쓰기 풀에 `THREAD_TITLE_PRIVILEGES` 가 다 있을 때만.
    let title_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::thread_title as tt;
            match write::missing_in(
                w,
                tt::THREAD_TITLE_PRIVILEGES,
                tt::THREAD_TITLE_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: thread title writes off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread title writes off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 A4b2 — MCP `thread.plan` 쓰기·`thread.plan.item`. 잠금: 계획 읽기가 켜짐(루트·가시성 판정을 같이 쓴다),
    // 쓰기 풀에 `PLAN_WRITE_PRIVILEGES` 가 다 있을 때만. 없으면 TS 가 답한다.
    let plan_write = match &state.write {
        Some(w) if thread_plan_read_on => {
            use harkroom_server::core::mcp::plan_write as p;
            match write::missing_in(
                w,
                p::PLAN_WRITE_PRIVILEGES,
                p::PLAN_WRITE_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: thread plan write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread plan write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // N1 — 단계 고침 기록. 권한이 따로라 없으면 기록만 끈다(계획 쓰기는 그대로).
    if let Some(w) = &plan_write {
        use harkroom_server::core::mcp::plan_write as p;
        match write::missing_in(w, p::PLAN_STEP_EDIT_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => p::set_step_edits(true),
            Ok(m) => {
                eprintln!("front: plan step edit log off — missing privileges {m:?}");
                refuse_missing_grants(&m);
            }
            Err(e) => eprintln!(
                "front: plan step edit log off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    let ask_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::ask as a;
            match write::missing_in(w, a::ASK_PRIVILEGES, a::ASK_SEQUENCE_PRIVILEGES).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: ask card core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: ask card core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C3b-3c — 권한 카드 거절. 세 겹: 선택 카드 코어(`ASK_PRIVILEGES`) 그리고 거절 두 겹 검사
    // (`DENY_PRIVILEGES` 칸 + 잠금 함수 EXECUTE). 꺼지면 `deny_pool` 이 까닭을 한 줄 남기고, 켜지면 아래 한 줄을 남긴다(W2).
    let ask_deny = match &ask_write {
        Some(w) => harkroom_server::core::decide_core::deny_pool(w).await,
        None => None,
    };
    if let Some(d) = &ask_deny {
        eprintln!("front: permission deny core on");
        // S5.4 12e — 거절 길의 만료 닫기 칸(fail-closed, 없으면 만료 409 는 TS).
        if harkroom_server::core::decide_approve::check_deny_expire_core(d).await {
            eprintln!("front: permission deny expire core on");
        }
    }
    // S5.3 B2 — 권한 카드 승인(소유자). 거절과 같은 세 겹에 grant·이벤트 쓰기 칸(`APPROVE_PRIVILEGES`)을 더한다(fail-closed).
    let ask_approve = match &ask_write {
        Some(w) => harkroom_server::core::decide_approve::approve_pool(w).await,
        None => None,
    };
    if let Some(w) = &ask_approve {
        eprintln!("front: permission approve core on");
        // S5.4 — 머지 거절 카드의 [이번 한 번](fail-closed, 칸이 없으면 TS).
        if harkroom_server::core::decide_merge_once::check_merge_once_core(w).await {
            eprintln!("front: permission merge once core on");
        }
        // S5.4 12e — 승인 길의 만료 닫기 칸(fail-closed, 없으면 만료 409 는 TS).
        if harkroom_server::core::decide_approve::check_decide_expire_core(w).await {
            eprintln!("front: permission decide expire core on");
        }
        // S5.3 C1 — 있는 위임장에 줄 쓰기 칸(fail-closed, 없으면 위임장 있는 승인은 TS).
        if harkroom_server::core::decide_approve::check_mandate_core(w).await {
            eprintln!("front: permission mandate core on");
            // S5.3 C3 — 위임장 있는 command 승인(새 칸 없음, C1 스위치를 따른다).
            if harkroom_server::core::decide_approve::mandate_command_core_on() {
                eprintln!("front: permission mandate command core on");
            }
            // S5.3 C2 — 위임장 새로 세우기 칸(fail-closed, 없으면 위임장 없는 approve_new_mandate 는 TS).
            if harkroom_server::core::decide_approve::new_mandate_core_on() {
                eprintln!("front: permission new mandate core on");
            }
        }
        // MG3 — 범위 줄의 회수·승인이 쓰는 칸(fail-closed: 없으면 범위 카드 승인은 쓰기 없이 거절되고 회수도 돌지 않는다).
        // 스위치가 꺼져 있으면 보지 않는다. 승인은 위임장 줄 칸(C1)도 켜져 있어야 한다.
        if harkroom_server::core::merge_scope::mode()
            != harkroom_server::core::merge_scope::Mode::Off
            && harkroom_server::core::decide_scope::check_scope_core(w).await
            && harkroom_server::core::decide_scope::scope_core_on()
        {
            eprintln!("front: merge scope approve on");
        }
    }
    // P3 B5 — 글 승인 입구 스위치: 글 승인이 고를 수 있는 결정(거절·[이번 한 번]·위임장 세우기)이 Rust 에서 다 켜졌을 때만
    // 넓은 체에 걸린 REST 글을 Rust 가 맡는다(fail-closed — 하나라도 꺼지면 글째 TS).
    let chat_decide_ok = harkroom_server::core::msg_post::ChatDecideSwitches {
        deny: ask_deny.is_some(),
        approve: ask_approve.is_some(),
        merge_once: ask_approve.is_some()
            && harkroom_server::core::decide_merge_once::merge_once_on(),
        mandate: ask_approve.is_some() && harkroom_server::core::decide_approve::mandate_core_on(),
        new_mandate: ask_approve.is_some()
            && harkroom_server::core::decide_approve::new_mandate_core_on(),
    };
    if chat_decide_ok.all_on() {
        eprintln!("front: chat approval decide switches on");
    } else {
        eprintln!("front: chat approval decide switches off — {chat_decide_ok:?}");
    }
    let chat_decide_ok = chat_decide_ok.all_on();
    // C3b B1 — `POST /agent/command-grants/match`(명령 grant 하나를 쓰고 감사). 쓰기 풀에
    // `MATCH_PRIVILEGES` 가 다 있을 때만(fail-closed) — 아니면 경로를 붙이지 않아 TS 가 받는다.
    let match_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::command_match as cm;
            match write::missing_in(w, cm::MATCH_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: command grant match core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: command grant match core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // 이번 실행 승인을 다른 턴에도 맞추는 문장은 표 둘을 더 읽는다 — 권한이 없으면 앞 문장으로 찾는다(`approval_line::turn_on`).
    if let Some(w) = &match_write {
        match harkroom_server::core::approval_line::check_turn(w).await {
            Ok(m) if m.is_empty() => eprintln!("front: command turn grant match on"),
            Ok(m) => {
                eprintln!("front: command turn grant match off — missing privileges {m:?}")
            }
            Err(e) => eprintln!(
                "front: command turn grant match off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // C1c-1 — 글 올리기(사람 최상위 글 뼈대). 잠금: 쓰기 풀에 `MESSAGE_POST_PRIVILEGES` 가 다 있을 때만.
    let post_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::msg_post as p;
            match write::missing_in(
                w,
                p::MESSAGE_POST_PRIVILEGES,
                p::MESSAGE_POST_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: message post core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(err) => {
                    eprintln!(
                        "front: message post core off — privilege check failed ({})",
                        db_trace::kind(&err)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C1c-4d — 암묵 위임 판정 기록은 글 쓰기 풀에 그 칸(`IMPLICIT_DELEGATION_PRIVILEGES`)까지 있을 때만 Rust 가 적는다. 없으면 부름이 든 에이전트 글만 TS 에 남는다.
    let implicit_ok = match &post_write {
        Some(w) => match write::missing_in(
            w,
            harkroom_server::core::implicit_delegation::IMPLICIT_DELEGATION_PRIVILEGES,
            &[],
        )
        .await
        {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: implicit delegation core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: implicit delegation core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        },
        None => false,
    };
    // C1c-4c — MCP `message.post` 는 글 쓰기 풀에 principal 옮겨 적기 칸(`MCP_POST_EXTRA_PRIVILEGES`)까지 있을 때만. 없으면 MCP 글만 TS 에 남는다.
    let mcp_post_ok = match &post_write {
        Some(w) => match write::missing_in(
            w,
            harkroom_server::core::msg_post::MCP_POST_EXTRA_PRIVILEGES,
            &[],
        )
        .await
        {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: mcp message.post core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: mcp message.post core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        },
        None => false,
    };
    // S5.4 CH4b-2 — 멤버 넣기·빼기. 잠금: 글 올리기 코어가 켜짐(시스템 글이 그 경로를 탄다),
    // 쓰기 풀에 멤버 권한이 다 있을 때만.
    let members_write = match &post_write {
        Some(w) => {
            use harkroom_server::core::channel_members as c;
            match write::missing_in(w, c::MEMBER_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: channel members core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: channel members core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // S5.4 TM2 — 스레드 모델 지정 풀기. 글 올리기 코어(시스템 줄이 스레드 안으로 그 경로를 탄다)와 풀기 권한이 다 있을 때만.
    let thread_model_clear = match &post_write {
        Some(w) => {
            use harkroom_server::core::thread_model_clear as c;
            match write::missing_in(w, c::THREAD_MODEL_CLEAR_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: thread model clear core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread model clear core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // P3 B4e — 소유자가 아닌 사람의 승인 뒤 소유자 알림 줄(카드 스레드 + 못 보면 DM). 승인 코어·글 경로·DM 칸이 다 있을 때만(fail-closed —
    // 없으면 소유자가 아닌 사람의 쓰기는 TS). 켜져도 `NON_OWNER_APPROVE_WIRED` 가 거짓이면 아직 쓰지 않는다.
    // 소유자가 아닌 사람의 승인 쓰기 칸(B4a·b, `NON_OWNER_APPROVE_PRIVILEGES`)도 같은 스위치에 묶는다 — 승인 풀에서 본다.
    let ask_owner_notice = match (&ask_approve, &post_write) {
        (Some(a), Some(w)) => {
            use harkroom_server::core::decide_owner_notice as on;
            let missing = match write::missing_in(
                a,
                harkroom_server::core::decide_approve::NON_OWNER_APPROVE_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => {
                    write::missing_in(w, on::OWNER_NOTICE_PRIVILEGES, &[]).await
                }
                other => other,
            };
            match missing {
                Ok(m) if m.is_empty() => Some(harkroom_server::core::msg_post::PostState {
                    read: state.pool.clone(),
                    write: w.clone(),
                    implicit_ok,
                }),
                Ok(m) => {
                    eprintln!(
                        "front: permission non-owner approve core off — missing privileges {m:?}"
                    );
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: permission non-owner approve core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    harkroom_server::core::decide_owner_notice::set_owner_notice_core(ask_owner_notice.is_some());
    // 최소 판 아래라 거절된 기기의 소유자 알림(DM 한 줄) — 글 경로·DM 칸·기기 읽기가 다 있을 때만. 없으면 거절은 알림 없이 돈다.
    if let Some(w) = &post_write {
        use harkroom_server::core::{decide_owner_notice as on, operator_outdated_notice as oo};
        let missing = match write::missing_in(w, on::OWNER_NOTICE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => write::missing_in(w, oo::NOTICE_PRIVILEGES, &[]).await,
            other => other,
        };
        match missing {
            Ok(m) if m.is_empty() => oo::enable(harkroom_server::core::msg_post::PostState {
                read: state.pool.clone(),
                write: w.clone(),
                implicit_ok,
            }),
            Ok(m) => eprintln!("front: operator outdated notice off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: operator outdated notice off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 샌드박스 안과 밖의 일이 섞이기 시작한 기기의 주인 알림(기기마다 한 번) — 없으면 기기 목록의 표시만 나온다.
    if let Some(w) = &post_write {
        use harkroom_server::core::{decide_owner_notice as on, mixed_device_notice as mn};
        let missing = match write::missing_in(w, on::OWNER_NOTICE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => write::missing_in(w, mn::NOTICE_PRIVILEGES, &[]).await,
            other => other,
        };
        match missing {
            Ok(m) if m.is_empty() => mn::enable(harkroom_server::core::msg_post::PostState {
                read: state.pool.clone(),
                write: w.clone(),
                implicit_ok,
            }),
            Ok(m) => eprintln!("front: mixed device notice off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: mixed device notice off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 새로 돌 수 있게 된 기기의 책임자 알림(DM 한 줄) — 도는 기기를 줄에서 정할 때만. 없으면 판정은 알림 없이 돈다.
    if let (true, Some(w)) = (
        harkroom_server::core::run_device::switch_from_env(),
        &post_write,
    ) {
        enable_run_device_notice(harkroom_server::core::msg_post::PostState {
            read: state.pool.clone(),
            write: w.clone(),
            implicit_ok,
        })
        .await;
    } else if harkroom_server::core::run_device::on() {
        eprintln!("front: !!! run device notice off — message writes are off");
    }
    // 공통 지시문이 남의 에이전트에 실리는 글을 바꿨을 때 그 주인에게 DM 한 줄 — 글 경로·DM 칸이 다 있을 때만.
    if let Some(w) = &post_write {
        use harkroom_server::core::{decide_owner_notice as on, shared_instructions_apply as ap};
        match write::missing_in(w, on::OWNER_NOTICE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {
                ap::enable_notices(harkroom_server::core::msg_post::PostState {
                    read: state.pool.clone(),
                    write: w.clone(),
                    implicit_ok,
                })
            }
            Ok(m) => eprintln!("front: shared instructions notice off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: shared instructions notice off — privilege check failed ({})",
                e.as_database_error().map_or("io", |_| "db")
            ),
        }
    }
    // 비밀 허락이 멈추면 비밀 주인에게 DM 카드 — 글 경로·DM 칸·카드 고치기 칸이 다 있을 때만. 없으면 정지는 알림 없이 된다.
    if let Some(w) = &post_write {
        use harkroom_server::core::{decide_owner_notice as on, grant_pause as gp};
        let need = [on::OWNER_NOTICE_PRIVILEGES, gp::PAUSE_NOTICE_PRIVILEGES].concat();
        match write::missing_in(w, &need, &[]).await {
            Ok(m) if m.is_empty() => gp::enable(harkroom_server::core::msg_post::PostState {
                read: state.pool.clone(),
                write: w.clone(),
                implicit_ok,
            }),
            Ok(m) => eprintln!("front: grant pause notice off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: grant pause notice off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // SW3 — 스위치 시험(`switch.trial` + 판정 루프). 장치 스위치(`HARKROOM_SWITCH_TRIAL=on`, 기본 꺼짐)가 켜져 있고 글 경로와
    // 시험 장치의 권한이 다 있을 때만. 없으면 도구는 거절만 하고 루프는 뜨지 않는다 — 스위치 읽기는 그대로다.
    let mut switch_trial_loop = None;
    let switch_trial_write = {
        use harkroom_server::core::switch_trial as trial;
        let dev = trial::device();
        match (&post_write, dev.on) {
            (_, false) => None,
            (None, true) => {
                eprintln!("front: switch trial off — no message post path");
                None
            }
            (Some(w), true) => {
                match write::missing_in(w, trial::SWITCH_TRIAL_PRIVILEGES, &[]).await {
                    Ok(m) if m.is_empty() => {
                        eprintln!(
                            "front: switch trial on ({} trial accounts, {} openers, {} specs)",
                            dev.accounts.len(),
                            dev.openers.len(),
                            trial::SPECS.len()
                        );
                        // 띄우는 것은 다른 서버 루프와 함께 아래에서 한다.
                        switch_trial_loop = Some((
                            w.clone(),
                            std::sync::Arc::new(harkroom_server::core::msg_post::PostState {
                                read: state.pool.clone(),
                                write: w.clone(),
                                implicit_ok,
                            }),
                        ));
                        Some(w.clone())
                    }
                    Ok(m) => {
                        eprintln!("front: switch trial off — missing privileges {m:?}");
                        None
                    }
                    Err(e) => {
                        eprintln!(
                            "front: switch trial off — privilege check failed ({})",
                            db_trace::kind(&e)
                        );
                        None
                    }
                }
            }
        }
    };
    // 자격 시스템 줄(단계·선호가 바뀜, 키 상한으로 같은 턴에 다른 키로 바뀜) — 단계 고르기가 `on` 이고 글 경로·이름 읽기 칸이 있을 때만.
    // 없으면 줄 없이 돈다(그때마다 로그 한 줄) — 켜기 전에 이 줄이 「on」 으로 찍히는지 본다.
    {
        use harkroom_server::core::{cred_line as cl, cred_tier as ct};
        if ct::mode() == Some(ct::Mode::On) {
            let missing = match &post_write {
                Some(w) => write::missing_in(w, cl::LINE_PRIVILEGES, &[])
                    .await
                    .map(|m| (m, Some(w))),
                None => Ok((Vec::new(), None)),
            };
            match missing {
                Ok((m, Some(w))) if m.is_empty() => {
                    cl::enable_line(harkroom_server::core::msg_post::PostState {
                        read: state.pool.clone(),
                        write: w.clone(),
                        implicit_ok,
                    });
                    eprintln!("front: credential line on");
                }
                Ok((_, None)) => {
                    eprintln!("front: credential line off — no post path")
                }
                Ok((m, _)) => {
                    eprintln!("front: credential line off — missing privileges {m:?}")
                }
                Err(_) => eprintln!("front: credential line off — privilege check failed"),
            }
        }
    }
    if ask_owner_notice.is_some() {
        eprintln!(
            "front: permission non-owner approve core on (wired: {})",
            harkroom_server::core::decide_approve::NON_OWNER_APPROVE_WIRED
        );
    }
    // 받을 `failed` 보고(CI 거절 아님)는 글 경로와 [`MERGE_RESULTS_WRITE_PRIVILEGES`] 가 다 있을 때만 Rust 가 적는다 — 없으면 TS.
    let merge_results_post = match (&post_write, &merge_results_read) {
        (Some(w), Some(_)) => {
            use harkroom_server::core::merge_checks as t;
            match write::missing_in(w, t::MERGE_RESULTS_WRITE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(harkroom_server::core::msg_post::PostState {
                    read: state.pool.clone(),
                    write: w.clone(),
                    implicit_ok,
                }),
                Ok(m) => {
                    eprintln!("front: merge results write off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: merge results write off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `POST /agent/merge-checks` 의 1회 승인 소모. 허락 길·글 경로가 켜졌고 [`MERGE_CHECKS_APPROVAL_PRIVILEGES`] 까지 있을 때만.
    let merge_checks_approve = match (&post_write, &merge_checks_allow) {
        (Some(w), Some(_)) => {
            use harkroom_server::core::merge_checks as t;
            match write::missing_in(w, t::MERGE_CHECKS_APPROVAL_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(harkroom_server::core::msg_post::PostState {
                    read: state.pool.clone(),
                    write: w.clone(),
                    implicit_ok,
                }),
                Ok(m) => {
                    eprintln!("front: merge checks approval off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: merge checks approval off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 — `POST /agent/api-results`. 글 올리기 코어(시스템 줄)와 [`API_RESULTS_PRIVILEGES`] 가 다 있을 때만.
    let api_results_write = match &post_write {
        Some(w) => {
            use harkroom_server::core::api_results as c;
            match write::missing_in(w, c::API_RESULTS_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: api results core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: api results core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // S5.4 — `POST /agent/pr-watches/{id}/status`. 글 올리기 코어(시스템 줄)와 [`PR_WATCH_STATUS_PRIVILEGES`] 가 다 있을 때만.
    let pr_watch_status_write = match &post_write {
        Some(w) => {
            use harkroom_server::core::pr_watch_status as c;
            match write::missing_in(w, c::PR_WATCH_STATUS_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: pr-watch status core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: pr-watch status core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 TP3 — 계획 자동 진행 끄기. 글 올리기 코어(시스템 줄이 스레드 안으로 그 경로를 탄다)와 끄기 칸 권한이 다 있을 때만.
    let thread_plan_auto_off = match &post_write {
        Some(w) => {
            use harkroom_server::core::thread_plan_auto_off as c;
            match write::missing_in(w, c::THREAD_PLAN_AUTO_OFF_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: thread plan auto-off core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread plan auto-off core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        None => None,
    };
    // MCP `thread.plan.item` 의 `auto` 칸(자동 진행 켜기·끄기). 끄기 칸·글 올리기에 더해 켜기 칸 권한까지 있을 때만 — 아니면 TS 에 남는다.
    let plan_auto_ok = match &thread_plan_auto_off {
        Some(w) => {
            use harkroom_server::core::mcp::plan_auto as c;
            match write::missing_in(w, c::PLAN_AUTO_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!(
                        "front: mcp thread.plan.item auto core off — missing privileges {m:?}"
                    );
                    refuse_missing_grants(&m);
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp thread.plan.item auto core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            }
        }
        None => false,
    };
    // 의무 쓰기(`agent.call` 의 의무 있는 부름·자기 조각)는 MCP 글 칸에 더해 위임 칸(`DELEGATE_WRITE_PRIVILEGES`)까지 있을 때만.
    // 없으면 게이트를 지난 위임만 TS 에 남는다(거절 갈래는 그대로 Rust).
    let mcp_delegate_ok = mcp_post_ok
        && match &post_write {
            Some(w) => match write::missing_in(
                w,
                harkroom_server::core::delegate_write::DELEGATE_WRITE_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: mcp obligation write core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp obligation write core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            },
            None => false,
        };
    // F1e-1 — `agent.call` 의 `paths` 는 위임 행에 경로 칸(212)이 있을 때만 받는다. 없으면 `paths` 를 준 부름만 거절된다.
    if let (true, Some(w)) = (mcp_delegate_ok, &post_write) {
        use harkroom_server::core::delegation_paths;
        match write::missing_in(w, delegation_paths::PATHS_WRITE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => delegation_paths::enable_write(),
            Ok(m) => eprintln!("front: delegation paths off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: delegation paths off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // CL-9 N1 — 글의 칸(224)은 INSERT 에 언제나 실린다. 글 쓰기 풀에 그 칸의 INSERT 권한이 없으면 글 쓰기가 실패하므로 크게 적고
    // 지표(`harkroom_chat_lane_blocked`)를 세운다 — `HARKROOM_REQUIRE_GRANTS=1` 이면 기동 거절.
    if let Some(w) = &post_write {
        use harkroom_server::core::chat_lane;
        let missing = match write::missing_in(w, chat_lane::LANE_WRITE_PRIVILEGES, &[]).await {
            Ok(m) => Some(m),
            Err(e) => {
                eprintln!(
                    "front: chat lane privilege check failed ({})",
                    db_trace::kind(&e)
                );
                None
            }
        };
        let (blocked, line) = chat_lane::boot_report(missing.as_deref());
        chat_lane::set_blocked(blocked);
        if let Some(line) = line {
            eprintln!("{line}");
        }
        if let (true, Some(m)) = (blocked, &missing) {
            refuse_missing_grants(m);
        }
    }
    // CL-9 N5 — 글을 일에 붙인다(240). 글 쓰기 풀에 `message.work_id` 쓰기 권한이 없으면 꺼진 채(지금 동작) 둔다.
    if let Some(w) = &post_write {
        use harkroom_server::core::message_work;
        match write::missing_in(w, message_work::WORK_ID_WRITE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {
                message_work::enable_write();
                eprintln!("front: message work_id on");
            }
            Ok(m) => eprintln!("front: message work_id off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: message work_id off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // P1 — `agent.call` 의 보고처는 위임 행에 보고처 칸(231)이 있을 때만 적는다. 없으면 자동 결정은 건너뛰고 `reportTo` 를 준 부름만 거절된다.
    if let (true, Some(w)) = (mcp_delegate_ok, &post_write) {
        use harkroom_server::core::call_report_to;
        match write::missing_in(w, call_report_to::REPORT_TO_WRITE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => call_report_to::enable_write(),
            Ok(m) => eprintln!("front: call reportTo off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: call reportTo off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // W1 — 깨움 행·임대에 위임 id 를 찍는다(253). 칸·권한이 없으면 꺼진 채 찍지 않는다(읽는 곳은 아직 없다).
    if let Some(w) = &post_write {
        use harkroom_server::core::delegation_thread;
        match write::missing_in(w, delegation_thread::STAMP_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => delegation_thread::enable(),
            Ok(m) => eprintln!("front: delegation thread stamp off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: delegation thread stamp off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 보고 장부(307) — 칸·표·권한이 없으면 스위치 `HARKROOM_REPORT_LEDGER` 를 켜도 적지 않는다.
    if let Some(w) = &post_write {
        use harkroom_server::core::report_ledger;
        match write::missing_in(w, report_ledger::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => report_ledger::enable(),
            Ok(m) => eprintln!("front: report ledger not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: report ledger not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // PR 과 위임 잇기(308) — 표·권한이 없으면 스위치 `HARKROOM_PR_LINK` 를 켜도 적지 않는다.
    if let Some(w) = &state.write {
        use harkroom_server::core::pr_link;
        match write::missing_in(w, pr_link::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => pr_link::enable(),
            Ok(m) => eprintln!("front: pr link not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: pr link not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 머지된 PR 이 나갔나(311) — 표·권한이 없으면 스위치 `HARKROOM_PR_USABLE` 를 켜도 적지 않는다.
    if let Some(w) = &state.write {
        use harkroom_server::core::pr_usable;
        match write::missing_in(w, pr_usable::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => pr_usable::enable(),
            Ok(m) => eprintln!("front: pr usable not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: pr usable not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 막힘·오래 걸림·기다림(310) — 표·권한이 없으면 스위치 `HARKROOM_DELEGATION_STUCK` 를 켜도 적지 않는다.
    if let Some(w) = &state.write {
        use harkroom_server::core::delegation_stuck;
        match write::missing_in(w, delegation_stuck::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => delegation_stuck::enable(),
            Ok(m) => eprintln!("front: delegation stuck not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: delegation stuck not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 멈춘 일(344) — 표·권한이 없으면 스위치 `HARKROOM_STALLED_WORK` 를 켜도 적지 않는다.
    if let Some(w) = &state.write {
        use harkroom_server::core::stalled_work;
        match write::missing_in(w, stalled_work::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => stalled_work::enable(),
            Ok(m) => eprintln!("front: stalled work not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: stalled work not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 되풀이 실패 세기(315) — 표·권한이 없으면 스위치 `HARKROOM_FAILURE_REPEAT` 를 켜도 세지 않는다.
    if let Some(w) = &state.write {
        use harkroom_server::core::failure_repeat;
        match write::missing_in(w, failure_repeat::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => failure_repeat::enable(),
            Ok(m) => eprintln!("front: failure repeat not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: failure repeat not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
        // 부르기(318) — 모자라면 `on` 이어도 세기만 한다. 글은 자동화 sweep 이 세우므로 그 권한도 함께 본다.
        use harkroom_server::core::{failure_call, msg_post};
        let needed = [
            failure_repeat::PRIVILEGES,
            failure_call::PRIVILEGES,
            msg_post::MESSAGE_POST_PRIVILEGES,
            harkroom_server::loops::automation::AUTOMATION_SWEEP_PRIVILEGES,
        ]
        .concat();
        match write::missing_in(w, &needed, msg_post::MESSAGE_POST_SEQUENCE_PRIVILEGES).await {
            Ok(m) if m.is_empty() => failure_call::enable(),
            Ok(m) => eprintln!("front: failure call not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: failure call not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 막힌 지 30분에 서버가 세우는 카드(313) — 표·권한이 없으면 스위치 `HARKROOM_STUCK_CARD` 를 켜도 세우지 않는다.
    if let Some(w) = &state.write {
        use harkroom_server::core::stuck_card;
        let needed = [
            stuck_card::PRIVILEGES,
            harkroom_server::core::delegation_stuck::PRIVILEGES,
            harkroom_server::core::msg_post::MESSAGE_POST_PRIVILEGES,
            harkroom_server::core::permission_card::LINK_PUSH_PRIVILEGES,
            harkroom_server::core::ask::ASK_PRIVILEGES,
            harkroom_server::core::turn_settle::SETTLE_CANCEL_PRIVILEGES,
            harkroom_server::core::cancel_down::CANCEL_DOWN_PRIVILEGES,
        ]
        .concat();
        match write::missing_in(w, &needed, &[]).await {
            Ok(m) if m.is_empty() => stuck_card::enable(w.clone()),
            Ok(m) => eprintln!("front: stuck card not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: stuck card not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 서버가 대신 쓰는 끝 글과 조용할 때 한 줄(317) — 표·권한이 없으면 스위치 `HARKROOM_END_NOTE`·`HARKROOM_QUIET_LINE` 을 켜도 쓰지 않는다.
    if let Some(w) = &state.write {
        use harkroom_server::core::report_post;
        let needed = [
            report_post::PRIVILEGES,
            harkroom_server::core::msg_post::MESSAGE_POST_PRIVILEGES,
            harkroom_server::core::permission_card::LINK_PUSH_PRIVILEGES,
        ]
        .concat();
        match write::missing_in(w, &needed, &[]).await {
            Ok(m) if m.is_empty() => report_post::enable(w.clone()),
            Ok(m) => eprintln!("front: report post not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: report post not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 턴이 쓸 연결 고르기(336) — 표·권한이 없으면 스위치 `HARKROOM_RUN_PICK` 을 켜도 돌지 않는다. 단계 고르기(`HARKROOM_CRED_TIER=on`)도 켜져야 한다.
    if let Some(w) = &post_write {
        use harkroom_server::core::run_pick;
        match write::missing_in(w, run_pick::RUN_PICK_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => run_pick::enable(),
            Ok(m) => eprintln!("front: run pick not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: run pick not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 턴이 돌 기기 고르기(355) — 표·권한이 없으면 스위치 `HARKROOM_DEVICE_PICK` 을 켜도 돌지 않는다. `HARKROOM_RUN_DEVICE` 도 켜져야 한다.
    if let Some(w) = &post_write {
        use harkroom_server::core::device_pick;
        match write::missing_in(w, device_pick::DEVICE_PICK_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => device_pick::enable(),
            Ok(m) => eprintln!("front: device pick not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: device pick not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 꺼진 기기를 기다리는 부름(357) — 표·권한이 없으면 기다리지 않고 전처럼 거절한다.
    if let Some(w) = &post_write {
        use harkroom_server::core::device_wait;
        match write::missing_in(w, device_wait::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => device_wait::enable(),
            Ok(m) => eprintln!("front: device wait not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: device wait not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 완료 보고의 새 칸(309) — 칸·권한이 없으면 스위치 `HARKROOM_REPORT_FIELDS` 를 켜도 받지 않는다.
    if let Some(w) = &post_write {
        use harkroom_server::core::report_fields;
        match write::missing_in(w, report_fields::PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => report_fields::enable(),
            Ok(m) => eprintln!("front: report fields not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: report fields not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 시킨 사람 잇기 — 임대·에이전트 글의 옆 칸에 새 값을 적는다(265·276). 칸·권한이 없으면 꺼진 채 적지 않고, 스위치
    // `HARKROOM_PRINCIPAL_ASK`·`HARKROOM_PRINCIPAL_WAKE` 를 켜도 지금 값 그대로다.
    if let Some(w) = &post_write {
        use harkroom_server::core::principal_shadow;
        match write::missing_in(w, principal_shadow::SHADOW_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {
                principal_shadow::enable();
                // PR 감시 구독 칸(277)은 따로 본다 — 없으면 감시 줄에만 적지 않는다.
                match write::missing_in(w, principal_shadow::WATCH_PRIVILEGES, &[]).await {
                    Ok(m) if m.is_empty() => principal_shadow::enable_watch(),
                    Ok(m) => {
                        eprintln!(
                            "front: principal shadow (pr watch) off — missing privileges {m:?}"
                        )
                    }
                    Err(e) => eprintln!(
                        "front: principal shadow (pr watch) off — privilege check failed ({})",
                        db_trace::kind(&e)
                    ),
                }
            }
            Ok(m) => eprintln!("front: principal shadow off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: principal shadow off — privilege check failed ({})",
                e.as_database_error().map_or("io", |_| "db")
            ),
        }
    }
    // 소유자 확인(`HARKROOM_OWNER_ASK`)이 쓰는 권한 — 모자라면 켰을 때 카드를 세우거나 읽지 못하므로 미리 적는다.
    if let Some(w) = &post_write {
        match harkroom_server::core::owner_ask::missing(w, &state.pool).await {
            Ok(m) if m.is_empty() => {}
            Ok(m) => eprintln!("front: owner approval not ready — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: owner approval not ready — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // 권한용 일 잇기(280) — 깨움·예약·임대에 정확히 아는 일을 적는다(읽는 판정 없음). 권한이 없으면 출처만 적고 일은 비운다.
    if let Some(w) = &post_write {
        use harkroom_server::core::wake_origin;
        match write::missing_in(w, wake_origin::AUTH_WORK_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {
                wake_origin::enable();
                // 한도 대기의 일 비우기(283)·취소 적기(285) — 없으면 그 쓰기만 빠진다.
                match write::missing_in(w, wake_origin::MARK_WORK_PRIVILEGES, &[]).await {
                    Ok(m) if m.is_empty() => {}
                    Ok(m) => {
                        eprintln!("front: wake work link (marks) off — missing privileges {m:?}")
                    }
                    Err(e) => eprintln!(
                        "front: wake work link (marks) unknown — privilege check failed ({})",
                        db_trace::kind(&e)
                    ),
                }
                // 시킨 본인의 멈춤이 PR 감시를 닫는 데 드는 권한 — 없으면 감시만 남는다.
                {
                    use harkroom_server::core::requester_wakes;
                    match write::missing_in(w, requester_wakes::WATCH_CLOSE_PRIVILEGES, &[]).await {
                        Ok(m) if m.is_empty() => requester_wakes::enable_watch(),
                        Ok(m) => eprintln!(
                            "front: requester stop (pr watch) off — missing privileges {m:?}"
                        ),
                        Err(e) => eprintln!(
                            "front: requester stop (pr watch) off — privilege check failed ({})",
                            db_trace::kind(&e)
                        ),
                    }
                }
                // 일이 안 적힌 머지 카드의 허락에서 원래 일을 찾는 데 드는 권한 — 없으면 그 답의 일만 빈다.
                {
                    use harkroom_server::core::card_resume;
                    match write::missing_in(w, card_resume::RESUME_PRIVILEGES, &[]).await {
                        Ok(m) if m.is_empty() => card_resume::enable(),
                        Ok(m) => eprintln!(
                            "front: wake work link (card resume) off — missing privileges {m:?}"
                        ),
                        Err(e) => eprintln!(
                            "front: wake work link (card resume) off — privilege check failed ({})",
                            db_trace::kind(&e)
                        ),
                    }
                }
                // 계획 단계 담당의 일을 잇는 데 드는 권한 — 없으면 그 깨움의 일만 빈다. 도는 턴을 채우는 권한은 또 따로 본다.
                {
                    use harkroom_server::core::step_work;
                    let sets = [
                        (step_work::STEP_WORK_PRIVILEGES, "step answer"),
                        (step_work::FILL_PRIVILEGES, "step fill"),
                    ];
                    for (i, (need, what)) in sets.into_iter().enumerate() {
                        match write::missing_in(w, need, &[]).await {
                            Ok(m) if m.is_empty() && i == 0 => step_work::enable(),
                            Ok(m) if m.is_empty() => step_work::enable_fill(),
                            Ok(m) => eprintln!(
                                "front: wake work link ({what}) off — missing privileges {m:?}"
                            ),
                            Err(e) => eprintln!(
                                "front: wake work link ({what}) off — privilege check failed ({})",
                                db_trace::kind(&e)
                            ),
                        }
                    }
                }
                // PR 감시의 갈래(283)는 따로 본다 — 없으면 감시로 깬 턴의 일만 비운다.
                match write::missing_in(w, wake_origin::WATCH_WORK_PRIVILEGES, &[]).await {
                    Ok(m) if m.is_empty() => wake_origin::enable_watch(),
                    Ok(m) => {
                        eprintln!("front: wake work link (pr watch) off — missing privileges {m:?}")
                    }
                    Err(e) => eprintln!(
                        "front: wake work link (pr watch) off — privilege check failed ({})",
                        db_trace::kind(&e)
                    ),
                }
            }
            Ok(m) => eprintln!("front: wake work link off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: wake work link off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // W2·V8 — 찍힌 위임 id 를 읽는다(스위치 `HARKROOM_DELEGATION_THREAD`: `shadow` 견주기만 · `on` update 자리만 씀). 권한이 없으면 꺼진다.
    if let Some(w) = &post_write {
        use harkroom_server::core::delegation_shadow;
        match write::missing_in(w, delegation_shadow::READ_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => delegation_shadow::enable(),
            Ok(m) => eprintln!("front: delegation thread shadow off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: delegation thread shadow off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // F1c-pw2 — `agent.call` 의 부모 위임은 위임 행에 부모 칸(232)이 있을 때만 적는다. 없으면 비운 채 지금처럼 돈다.
    if let (true, Some(w)) = (mcp_delegate_ok, &post_write) {
        use harkroom_server::core::call_parent;
        match write::missing_in(w, call_parent::PARENT_WRITE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => call_parent::enable_write(),
            Ok(m) => eprintln!("front: call parent off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: call parent off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // S5.4 A3 — MCP `turn.wake` 는 MCP 글 칸에 더해 agent_wake 칸(`TURN_WAKE_PRIVILEGES`)까지 있을 때만. 없으면 TS 에 남는다.
    let mcp_wake_ok = mcp_post_ok
        && match &post_write {
            Some(w) => match write::missing_in(
                w,
                harkroom_server::core::mcp::turn_wake::TURN_WAKE_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: mcp turn.wake core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp turn.wake core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            },
            None => false,
        };
    // S5.4 MCP 3 — MCP `skill.propose`. 글 쓰기 풀에 제안 행 칸이 다 있을 때만 — 아니면 TS 에 남는다.
    // MCP `artifact.publish` 새 안(v1) — 글 쓰기 풀에 아티팩트 행·업로드 정리 칸이 다 있고 첨부 저장소가 있을 때만. 아니면 게시는 TS.
    let mcp_artifact_ok = mcp_post_ok
        && artifact_storage.is_some()
        && match &post_write {
            Some(w) => {
                use harkroom_server::core::mcp::{artifact_publish as ap, artifact_write as aw};
                let need: Vec<(&str, &str)> = aw::ARTIFACT_PUBLISH_PRIVILEGES
                    .iter()
                    .chain(ap::ARTIFACT_UPLOAD_CLEANUP_PRIVILEGES)
                    .chain(harkroom_server::core::attachment_upload::UPLOAD_PRIVILEGES)
                    .copied()
                    .collect();
                match write::missing_in(w, &need, &[]).await {
                    Ok(m) if m.is_empty() => true,
                    Ok(m) => {
                        eprintln!(
                            "front: mcp artifact.publish core off — missing privileges {m:?}"
                        );
                        refuse_missing_grants(&m);
                        false
                    }
                    Err(e) => {
                        eprintln!(
                            "front: mcp artifact.publish core off — privilege check failed ({})",
                            db_trace::kind(&e)
                        );
                        false
                    }
                }
            }
            None => false,
        };
    // 고쳐 올리기(`artifactId`)·표지(`coverAttachmentId`)는 칸이 더 있을 때만 — 없으면 그 모양만 TS 로 넘긴다(새 안은 그대로 Rust).
    let artifact_extra = |name: &'static str, need: &'static [(&'static str, &'static str)]| {
        let w = post_write.clone();
        async move {
            if !mcp_artifact_ok {
                return false;
            }
            let Some(w) = w else { return false };
            match write::missing_in(&w, need, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: mcp artifact.publish {name} off — missing privileges {m:?}");
                    false
                }
                Err(_) => false,
            }
        }
    };
    let mcp_artifact_revise = artifact_extra(
        "artifactId",
        harkroom_server::core::mcp::artifact_write::ARTIFACT_REVISE_PRIVILEGES,
    )
    .await;
    let mcp_artifact_cover = artifact_extra(
        "coverAttachmentId",
        harkroom_server::core::mcp::artifact_write::ARTIFACT_COVER_PRIVILEGES,
    )
    .await;
    let mcp_artifact_inline = artifact_extra(
        "display",
        harkroom_server::core::mcp::artifact_write::ARTIFACT_INLINE_PRIVILEGES,
    )
    .await;
    let mcp_skill_ok = mcp_post_ok
        && match &post_write {
            Some(w) => match write::missing_in(
                w,
                harkroom_server::core::mcp::skill_propose::SKILL_PROPOSE_PRIVILEGES,
                &[],
            )
            .await
            {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: mcp skill.propose core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    false
                }
                Err(e) => {
                    eprintln!(
                        "front: mcp skill.propose core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    false
                }
            },
            None => false,
        };
    // C3a-3c — 글 고치기. 위 블록들과 같이 쓰기 역할에 그 권한이 **하나라도 없으면** 붙이지 않는다(그 경로는 TS 가 받는다).
    let edit_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::msg_edit as e;
            match write::missing_in(
                w,
                e::MESSAGE_EDIT_PRIVILEGES,
                e::MESSAGE_EDIT_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: message edit core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(err) => {
                    eprintln!(
                        "front: message edit core off — privilege check failed ({})",
                        db_trace::kind(&err)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    let delete_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::msg_delete as d;
            match write::missing_in(
                w,
                d::MESSAGE_DELETE_PRIVILEGES,
                d::MESSAGE_DELETE_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: message delete core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: message delete core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C6a-1 — 인박스 읽음 표시(`POST /inbox/read`). 쓰기 풀에 그 칸 권한이 있을 때만 — 아니면 TS 에 남는다.
    let inbox_read_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::inbox_read as ir;
            match write::missing_in(w, ir::INBOX_READ_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: inbox read core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: inbox read core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // C6b-2 — 턴 임대 세 줄(`/agent/turn-leases*`). 잠금: 쓰기 풀에 `TURN_LEASE_PRIVILEGES` 가 다 있을 때만.
    let lease_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::turn_lease as l;
            match write::missing_in(w, l::TURN_LEASE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: turn lease core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: turn lease core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // V10b — 턴 임대의 기기 넘김(스위치 `HARKROOM_LEASE_HANDOVER`, 기본 꺼짐). 발급 길이 잡은 줄·스레드 임대를 읽을 수 있을 때만 연다.
    if let Some(w) = &lease_write {
        use harkroom_server::core::turn_lease as l;
        match write::missing_in(w, l::LEASE_HANDOVER_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => l::enable_handover(),
            Ok(m) => eprintln!("front: lease handover off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: lease handover off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // C6a-2 — 스레드 처리 상태(`PUT /inbox/threads/{rootId}`). 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS 에 남는다.
    let inbox_thread_write = match &state.write {
        Some(w) => {
            use harkroom_server::core::inbox_thread as it;
            match write::missing_in(
                w,
                it::INBOX_THREAD_PRIVILEGES,
                it::INBOX_THREAD_SEQUENCE_PRIVILEGES,
            )
            .await
            {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: inbox thread core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: inbox thread core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    let operator_on = operator_write.is_some();
    // S5.4 TM4 — 스레드 모델 지정(`PUT …/agent-models/{agentId}`). 하네스 목록을 스냅숏으로 보므로 오퍼레이터 코어가 Rust 일 때만,
    // 그리고 글 올리기 코어(시스템 줄)와 지정 권한이 다 있을 때만 — 아니면 TS 에 남는다.
    let thread_model_set = match (&post_write, operator_on) {
        (Some(w), true) => {
            use harkroom_server::core::thread_model_set as c;
            {
                use harkroom_server::core::thread_models_read as tm;
                let set = matches!(write::missing_in(w, tm::HARNESS_SET_PRIVILEGES, &[]).await, Ok(m) if m.is_empty());
                tm::WRITE_HARNESS_SET.store(set, std::sync::atomic::Ordering::Relaxed);
                eprintln!("front: thread model set harness set write={set}");
            }
            match write::missing_in(w, c::THREAD_MODEL_SET_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: thread model set core off — missing privileges {m:?}");
                    refuse_missing_grants(&m);
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread model set core off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    let rest_models_ok = thread_model_set.is_some();
    // CR2 — 사람이 스레드 자격을 고르고 바꾸는 길(`…/agent-credentials`). 자격 줄 해석이 켜져 있고 글 올리기 코어(시스템 줄)와
    // 그 칸 권한이 다 있을 때만 붙인다. 없으면 길만 없다(404) — 해석과 고정은 그대로 돈다.
    let thread_credential = match (
        &post_write,
        harkroom_server::core::agent_exec_credential::pool().is_some(),
    ) {
        (Some(w), true) => {
            use harkroom_server::core::thread_credential as c;
            match write::missing_in(w, c::THREAD_CREDENTIAL_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => Some(w.clone()),
                Ok(m) => {
                    eprintln!("front: thread credential routes off — missing privileges {m:?}");
                    None
                }
                Err(e) => {
                    eprintln!(
                        "front: thread credential routes off — privilege check failed ({})",
                        db_trace::kind(&e)
                    );
                    None
                }
            }
        }
        _ => None,
    };
    // S5.4 TM3 — `GET /agents/{agentId}/model-options`: 오퍼레이터 코어 + 읽기 칸 권한.
    let agent_model_options = operator_on && {
        use harkroom_server::core::agent_model_options as mo;
        match write::missing_in(&state.pool, mo::AGENT_MODEL_OPTIONS_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: agent model-options core off — missing privileges {m:?}");
                refuse_missing_grants(&m);
                false
            }
            Err(e) => {
                eprintln!(
                    "front: agent model-options core off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                false
            }
        }
    };
    // C6c-3 — 릴레이 세션 사본은 오퍼레이터 코어와 함께만 선다(한 스위치). 허브 줄을 못 넣으면 사본 없이 릴레이만 돈다(TS 와 같음).
    let relay_live = match &operator_write {
        Some(w) => match harkroom_server::core::relay_live::SessionLive::start(
            w.clone(),
            harkroom_server::core::relay_live::LiveOpts {
                // R1 — 턴 살아 있음 신호. 쓰는 풀에 권한이 있을 때만 켠다. 없으면 신호만 꺼지고 사본·릴레이는 그대로 돈다.
                signal: {
                    use harkroom_server::core::thread_turns as t;
                    match write::missing_in(
                        w,
                        t::THREAD_TURNS_SIGNAL_PRIVILEGES,
                        t::THREAD_TURNS_SIGNAL_SEQUENCE_PRIVILEGES,
                    )
                    .await
                    {
                        Ok(m) if m.is_empty() => true,
                        Ok(m) => {
                            eprintln!("front: thread turns signal off — missing privileges {m:?}");
                            false
                        }
                        Err(e) => {
                            eprintln!(
                                "front: thread turns signal off — privilege check failed ({})",
                                db_trace::kind(&e)
                            );
                            false
                        }
                    }
                },
                ..Default::default()
            },
        )
        .await
        {
            Ok(l) => Some(l),
            Err(e) => {
                eprintln!("front: relay session copy off ({})", db_trace::kind(&e));
                None
            }
        },
        None => None,
    };
    let core_router = {
        let hub = harkroom_server::core::events::Hub::new();
        harkroom_server::core::events::spawn_outbox_listener(
            state.pool.clone(),
            db.clone(),
            hub.clone(),
        );
        let core = harkroom_server::core::ws::Core::new(
            state.pool.clone(),
            hub,
            harkroom_server::core::ws::parse_origins(std::env::var("CORS_ORIGINS").ok().as_deref()),
            harkroom_server::core::ws::Timing::from_env(),
        );
        let auth = harkroom_server::auth::AuthPools {
            read: state.pool.clone(),
            write: state.write.clone(),
        };
        let mut core_routes =
            harkroom_server::core::ws::routes(core.clone(), auth.clone(), state.cors.clone());
        // C1b-1a — 메시지 읽기(`GET /messages/{id}`). 읽기 풀만 쓴다.
        let reads = harkroom_server::core::msg_read::routes(
            state.pool.clone(),
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(reads.router);
        core_routes.http.extend(reads.http);
        core_routes.sockets.extend(reads.sockets);
        // 링크 미리보기 요약(`POST /messages/previews`·`POST /attachments/meta`). 읽기 풀만 쓴다.
        let previews = harkroom_server::core::ref_previews::routes(
            state.pool.clone(),
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(previews.router);
        core_routes.http.extend(previews.http);
        core_routes.sockets.extend(previews.sockets);
        // C1e-1 — 채널 읽기(GET 9줄). 읽기 풀만 쓴다.
        let channels = harkroom_server::core::channels::routes(
            state.pool.clone(),
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(channels.router);
        core_routes.http.extend(channels.http);
        core_routes.sockets.extend(channels.sockets);
        // S5.4 MS2a — 메시지 검색(`GET /search`). 읽기 풀만 쓴다(MCP `message.search` 와 같은 문장). `@handle`·기간도 Rust 가 푼다.
        let search = harkroom_server::core::search_rest::routes(
            harkroom_server::core::search_rest::SearchState {
                pool: state.pool.clone(),
            },
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(search.router);
        core_routes.http.extend(search.http);
        core_routes.sockets.extend(search.sockets);
        // S5.4 MS2b — 받은함 목록(`GET /inbox`). 읽기 풀만 쓴다. `threads`·위임 v2 켜짐(또는 모름)·형식이 애매한 질의는 TS 로.
        let inbox_rest = harkroom_server::core::inbox_rest::routes(
            harkroom_server::core::inbox_rest::InboxRestState {
                pool: state.pool.clone(),
            },
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(inbox_rest.router);
        core_routes.http.extend(inbox_rest.http);
        core_routes.sockets.extend(inbox_rest.sockets);
        // S5.4 MS2c-2 — 「내 작업」 보드(`GET /inbox/board`). 판 태그 304·간추림·압축. 읽기 풀만 쓴다. 위임 v2 모름·모르는 질의는 TS 로.
        let inbox_board = harkroom_server::core::inbox_board::routes(
            harkroom_server::core::inbox_board::InboxBoardState {
                pool: state.pool.clone(),
            },
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(inbox_board.router);
        core_routes.http.extend(inbox_board.http);
        core_routes.sockets.extend(inbox_board.sockets);
        // C3b-3d — 카드 버튼을 그릴지(`GET /agents/{id}/decide-check`). 잠그지 않는 판정이라 읽기 풀만 쓴다.
        let decide_check = harkroom_server::core::decide_check::routes(
            state.pool.clone(),
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(decide_check.router);
        core_routes.http.extend(decide_check.http);
        core_routes.sockets.extend(decide_check.sockets);
        // S5.4 TM1 — 스레드 모델 지정 읽기. 읽기 역할에 SELECT 가 다 있을 때만 — 정하기·풀기(PUT·DELETE)는 언제나 TS.
        if channel_files_on {
            let cf = harkroom_server::core::channel_files::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(cf.router);
            core_routes.http.extend(cf.http);
            core_routes.sockets.extend(cf.sockets);
        }
        if thread_results_read {
            let tr = harkroom_server::core::thread_results_read::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(tr.router);
            core_routes.http.extend(tr.http);
            core_routes.sockets.extend(tr.sockets);
        }
        if thread_models_read {
            let tm = harkroom_server::core::thread_models_read::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(tm.router);
            core_routes.http.extend(tm.http);
            core_routes.sockets.extend(tm.sockets);
        }
        // S5.4 TM3 — `GET /agents/{agentId}/model-options`. 오퍼레이터 코어가 Rust 일 때만(하네스 목록이 스냅숏에서 같은 답이다)
        // + 읽기 칸 권한이 있을 때만 — 아니면 TS 에 남는다.
        if agent_model_options {
            let r = harkroom_server::core::agent_model_options::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(r.router);
            core_routes.http.extend(r.http);
            core_routes.sockets.extend(r.sockets);
        }
        // C3b grant 읽기 줄 — 러너·오퍼레이터가 읽는 `GET /agent/tool-allows`·`/agent/command-grants`. 읽기 풀만(match 는 아래 B1).
        // S5.4 AT1 — 자동화 읽기(`GET /automations`·`GET /automations/{id}`). 읽기 풀만 쓴다 — 지우기·만들기·수신은 TS.
        let automations = harkroom_server::core::automations_read::routes(
            state.pool.clone(),
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(automations.router);
        core_routes.http.extend(automations.http);
        core_routes.sockets.extend(automations.sockets);
        // S5.4 MD1 — 위임장 줄 읽기(`GET /mandates/{id}/lines`). 읽기 풀만 — 줄 빼기·위임 끝내기는 TS.
        let mandate_lines = harkroom_server::core::mandate_lines_read::routes(
            state.pool.clone(),
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(mandate_lines.router);
        core_routes.http.extend(mandate_lines.http);
        core_routes.sockets.extend(mandate_lines.sockets);
        let grant_reads = harkroom_server::core::grant_reads::routes(
            state.pool.clone(),
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(grant_reads.router);
        core_routes.http.extend(grant_reads.http);
        core_routes.sockets.extend(grant_reads.sockets);
        if agent_grants_read_on {
            let ag = harkroom_server::core::agent_grants_read::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ag.router);
            core_routes.http.extend(ag.http);
            core_routes.sockets.extend(ag.sockets);
        }
        if merge_peek_on {
            let mp = harkroom_server::core::merge_approval_peek::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(mp.router);
            core_routes.http.extend(mp.http);
            core_routes.sockets.extend(mp.sockets);
        }
        // P4 — 위임 대기 줄 허락·거절 2줄. 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(w) = grant_decide_write {
            let gd =
                harkroom_server::core::grant_decide::routes(w, auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(gd.router);
            core_routes.http.extend(gd.http);
            core_routes.sockets.extend(gd.sockets);
        }
        // MG1 — 검토 판정 적기 1줄. 스위치가 shadow·on 이고 권한이 있을 때만.
        if let Some(w) = review_verdict_write {
            use harkroom_server::core::review_verdict as rv;
            let gates = rv::Gates::from_env();
            if gates.is_empty() {
                eprintln!(
                    "front: review verdicts — no reviewer is set ({} empty or malformed), every record is refused",
                    rv::GATES_ENV
                );
            }
            let r = rv::routes(w, auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(r.router);
            core_routes.http.extend(r.http);
            core_routes.sockets.extend(r.sockets);
        }
        // P4 — pr.status 읽기 허락 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(w) = pr_status_checks_write {
            let ps = harkroom_server::core::pr_status_checks::routes(
                w,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ps.router);
            core_routes.http.extend(ps.http);
            core_routes.sockets.extend(ps.sockets);
        }
        if let Some(w) = merge_denial_grant_write {
            let mg = harkroom_server::core::merge_denial_grant::routes(
                w,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(mg.router);
            core_routes.http.extend(mg.http);
            core_routes.sockets.extend(mg.sockets);
        }
        if let Some(w) = merge_closed_write {
            let mc =
                harkroom_server::core::merge_closed::routes(w, auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(mc.router);
            core_routes.http.extend(mc.http);
            core_routes.sockets.extend(mc.sockets);
        }
        if let Some(w) = work_push_write {
            let wp = harkroom_server::core::work_push::routes(w, auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(wp.router);
            core_routes.http.extend(wp.http);
            core_routes.sockets.extend(wp.sockets);
        }
        if let (true, Some(w)) = (harkroom_server::core::pr_link::ready(), &state.write) {
            let pl =
                harkroom_server::core::pr_link::routes(w.clone(), auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(pl.router);
            core_routes.http.extend(pl.http);
            core_routes.sockets.extend(pl.sockets);
        }
        if let (true, Some(w)) = (harkroom_server::core::pr_usable::ready(), &state.write) {
            let pu = harkroom_server::core::pr_usable::routes(
                w.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(pu.router);
            core_routes.http.extend(pu.http);
            core_routes.sockets.extend(pu.sockets);
        }
        if command_look_on {
            let cl = harkroom_server::core::command_look::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(cl.router);
            core_routes.http.extend(cl.http);
            core_routes.sockets.extend(cl.sockets);
        }
        if let Some(w) = pr_watch_due_write {
            let pd =
                harkroom_server::core::pr_watch_due::routes(w, auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(pd.router);
            core_routes.http.extend(pd.http);
            core_routes.sockets.extend(pd.sockets);
        }
        if link_preview_read_on {
            let lp = harkroom_server::core::link_preview_read::routes(
                harkroom_server::core::link_preview_read::LinkPreviewState {
                    read: state.pool.clone(),
                    // 글 쓰기 풀(그 권한에 link_preview 칸이 들어 있다) — 없으면 만료된 행은 TS 로 넘긴다.
                    write: post_write.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(lp.router);
            core_routes.http.extend(lp.http);
            core_routes.sockets.extend(lp.sockets);
        }
        if collab_read_on {
            let c = harkroom_server::core::collab_read::routes(
                harkroom_server::core::collab_read::CollabState::new(state.pool.clone()),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(c.router);
            core_routes.http.extend(c.http);
            core_routes.sockets.extend(c.sockets);
        }
        if agent_wakes_read_on {
            let aw = harkroom_server::core::agent_wakes_read::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(aw.router);
            core_routes.http.extend(aw.http);
            core_routes.sockets.extend(aw.sockets);
        }
        if thread_turns_read_on {
            let tt = harkroom_server::core::thread_turns::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(tt.router);
            core_routes.http.extend(tt.http);
            core_routes.sockets.extend(tt.sockets);
        }
        if thread_progress_read_on {
            let tp = harkroom_server::core::thread_progress::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(tp.router);
            core_routes.http.extend(tp.http);
            core_routes.sockets.extend(tp.sockets);
        }
        // 실행 직전의 명령 판정(`POST /agent/command-judge`). 늘 붙인다 — 켜졌는데 권한이 모자라면 경로가 503 으로 답한다.
        let cj = harkroom_server::core::command_judge::routes(
            harkroom_server::core::command_judge::JudgeState {
                read: state.pool.clone(),
                write: match_write.clone(),
            },
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(cj.router);
        core_routes.http.extend(cj.http);
        core_routes.sockets.extend(cj.sockets);
        // C3b B1 — 명령 grant 쓰기(`POST /agent/command-grants/match`). 쓰기 풀 권한이 다 있을 때만.
        if let Some(write) = match_write {
            let m = harkroom_server::core::command_match::routes(
                harkroom_server::core::command_match::MatchState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(m.router);
            core_routes.http.extend(m.http);
            core_routes.sockets.extend(m.sockets);
        }
        // codex PermissionRequest hook — 자기가 세운 정확한 명령 카드의 답 읽기(`POST /agent/command-requests/state`).
        // 쓰기 풀에 `STATE_PRIVILEGES` 가 다 있을 때만(fail-closed). 처음 묻는 임대가 요청을 차지한다(그 턴만, mig 252).
        if let Some(w) = &state.write {
            use harkroom_server::core::command_request_state as crs;
            match write::missing_in(w, crs::STATE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => {
                    let st = crs::StateState {
                        read: state.pool.clone(),
                        write: w.clone(),
                    };
                    let r = crs::routes(st, auth.clone(), state.cors.clone());
                    core_routes.router = core_routes.router.merge(r.router);
                    core_routes.http.extend(r.http);
                    core_routes.sockets.extend(r.sockets);
                }
                Ok(m) => eprintln!("front: command request state off — missing privileges {m:?}"),
                Err(e) => eprintln!("front: command request state off — {e}"),
            }
        }
        // C1b-1b — 채널·스레드 목록(`GET /channels/{id}/messages`). 같은 경로의 `POST` 는 fallback 으로 TS.
        let lists = harkroom_server::core::msg_list::routes(
            state.pool.clone(),
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(lists.router);
        core_routes.http.extend(lists.http);
        core_routes.sockets.extend(lists.sockets);
        // C3a-1 — 리액션 쓰기(`PUT`·`DELETE …/reactions/{emoji}`). 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        let mcp_react_write = react_write.clone();
        if let Some(write) = react_write {
            let react = harkroom_server::core::msg_react::routes(
                harkroom_server::core::msg_react::ReactState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(react.router);
            core_routes.http.extend(react.http);
            core_routes.sockets.extend(react.sockets);
        }
        // S5.4 CH1 — 섹션 쓰기 4줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다(`GET /channel-sections` 는 읽기 코어 것).
        if let Some(write) = section_write {
            let sec = harkroom_server::core::sections_write::routes(
                harkroom_server::core::sections_write::SectionState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(sec.router);
            core_routes.http.extend(sec.http);
            core_routes.sockets.extend(sec.sockets);
        }
        // S5.4 CH3c — 채널 선호·옛 섹션 이름 2줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = pref_write {
            let pw = harkroom_server::core::channel_pref_write::routes(
                harkroom_server::core::channel_pref_write::PrefState { write },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(pw.router);
            core_routes.http.extend(pw.http);
            core_routes.sockets.extend(pw.sockets);
        }
        // S5.4 AC1 — 내 상태·PAT 4줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = account_self_write {
            let acc = harkroom_server::core::account_self::routes(
                harkroom_server::core::account_self::AccountSelfState {
                    read: state.pool.clone(),
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(acc.router);
            core_routes.http.extend(acc.http);
            core_routes.sockets.extend(acc.sockets);
        }
        // S5.4 AC4 — handle 바꾸기 2줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = account_handle_write {
            let ah = harkroom_server::core::account_handle::routes(
                harkroom_server::core::account_handle::AccountHandleState {
                    read: state.pool.clone(),
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ah.router);
            core_routes.http.extend(ah.http);
            core_routes.sockets.extend(ah.sockets);
        }
        // S5.4 AT2 — 자동화 수신 끄기. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = automations_write {
            let aw = harkroom_server::core::automations_write::routes(
                write,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(aw.router);
            core_routes.http.extend(aw.http);
            core_routes.sockets.extend(aw.sockets);
        }
        // S5.4 AT5 — 자동화 만들기. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = automation_create {
            let ac = harkroom_server::core::automation_create::routes(
                harkroom_server::core::automation_create::CreateState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ac.router);
            core_routes.http.extend(ac.http);
            core_routes.sockets.extend(ac.sockets);
        }
        // S5.4 AT4 — 자동화 제안 승인. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = automation_approve {
            let ap = harkroom_server::core::automation_approve::routes(
                harkroom_server::core::automation_approve::ApproveState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ap.router);
            core_routes.http.extend(ap.http);
            core_routes.sockets.extend(ap.sockets);
        }
        // S5.4 AT3 — 자동화 「지금 한 번」. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = automation_run_now {
            let rn = harkroom_server::core::automation_run_now::routes(
                harkroom_server::core::automation_run_now::RunNowState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(rn.router);
            core_routes.http.extend(rn.http);
            core_routes.sockets.extend(rn.sockets);
        }
        // S5.4 AT7 — 들어오는 hook(github·generic). 읽기 풀에 수신 비밀 칸 SELECT 가 있을 때만 — 아니면 TS 에 남는다.
        // S5.4 AT8 — 수신 켜기. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = automation_ingress_issue {
            use harkroom_server::core::automation_ingress_issue as k;
            let ii = k::routes(
                k::IssueState::new(state.pool.clone(), write),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ii.router);
            core_routes.http.extend(ii.http);
            core_routes.sockets.extend(ii.sockets);
        }
        if automation_hooks_on {
            use harkroom_server::core::automation_hooks as k;
            let hk = k::routes(
                k::HooksState::new(state.pool.clone(), automation_hooks_write),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(hk.router);
            core_routes.http.extend(hk.http);
            core_routes.sockets.extend(hk.sockets);
        }
        // S5.4 결정 5 — 자동화 지우기. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = automation_delete {
            let ad = harkroom_server::core::automation_delete::routes(
                write,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ad.router);
            core_routes.http.extend(ad.http);
            core_routes.sockets.extend(ad.sockets);
        }
        // S5.4 MD2 — 위임장 줄 빼기. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = mandate_line_revoke {
            let ml = harkroom_server::core::mandate_line_revoke::routes(
                harkroom_server::core::mandate_line_revoke::MandateLineRevokeState { write },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ml.router);
            core_routes.http.extend(ml.http);
            core_routes.sockets.extend(ml.sockets);
        }
        if let Some(write) = work_line_revoke {
            let wl = harkroom_server::core::work_line_revoke::routes(
                write,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(wl.router);
            core_routes.http.extend(wl.http);
            core_routes.sockets.extend(wl.sockets);
        }
        // S5.4 AT6 — 자동화 고치기. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = automation_patch {
            let ap = harkroom_server::core::automation_patch::routes(
                harkroom_server::core::automation_patch::PatchState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ap.router);
            core_routes.http.extend(ap.http);
            core_routes.sockets.extend(ap.sockets);
        }
        // S5.4 결정 5 — 위임 끝. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = mandate_end {
            let me = harkroom_server::core::mandate_end::routes(
                harkroom_server::core::mandate_end::MandateEndState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(me.router);
            core_routes.http.extend(me.http);
            core_routes.sockets.extend(me.sockets);
        }
        // API 키 연결 관리 길. 권한이 다 있을 때만.
        if let Some(write) = exec_combo {
            let xc = harkroom_server::core::exec_combo_routes::routes(
                harkroom_server::core::exec_combo_routes::ExecComboState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(xc.router);
            core_routes.http.extend(xc.http);
            core_routes.sockets.extend(xc.sockets);
        }
        // CR1 — 실행 자격 줄 관리 길. 권한이 다 있을 때만.
        if let Some(write) = exec_credential {
            let xc = harkroom_server::core::exec_credential_routes::routes(
                harkroom_server::core::exec_combo_routes::ExecComboState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
                exec_credential_rename,
                exec_line_status,
                account_side,
            );
            core_routes.router = core_routes.router.merge(xc.router);
            core_routes.http.extend(xc.http);
            core_routes.sockets.extend(xc.sockets);
        }
        if let Some(st) = mcp_login {
            use harkroom_server::core::mcp_login_routes as m;
            m::spawn_loop(st.ctx.clone(), st.mode);
            // 비우는 중에는 길을 붙이지 않는다.
            if st.mode == m::Mode::On {
                let x = m::routes(st, auth.clone(), state.cors.clone());
                core_routes.router = core_routes.router.merge(x.router);
                core_routes.http.extend(x.http);
                core_routes.sockets.extend(x.sockets);
            }
        }
        // K1 — 키 넣기 한 동작. 권한·키링이 다 있을 때만.
        if let Some(st) = exec_key_enter {
            let xc =
                harkroom_server::core::exec_key_enter::routes(st, auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(xc.router);
            core_routes.http.extend(xc.http);
            core_routes.sockets.extend(xc.sockets);
        }
        // 키를 한곳에서 넣고 다루기. 권한·키링이 다 있을 때만.
        if let Some(st) = exec_key_central {
            let xc = harkroom_server::core::exec_key_central::routes(
                st,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(xc.router);
            core_routes.http.extend(xc.http);
            core_routes.sockets.extend(xc.sockets);
        }
        // 넣은 키의 설정 고치기. 권한·키링이 다 있을 때만.
        if let Some(st) = exec_key_edit {
            let xc =
                harkroom_server::core::exec_key_edit::routes(st, auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(xc.router);
            core_routes.http.extend(xc.http);
            core_routes.sockets.extend(xc.sockets);
        }
        // K2b — 키 바꾸기. 권한·키링이 다 있을 때만.
        if let Some(st) = exec_key_replace {
            let xc = harkroom_server::core::exec_key_replace::routes(
                st,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(xc.router);
            core_routes.http.extend(xc.http);
            core_routes.sockets.extend(xc.sockets);
        }
        // S5.4 — API 연결 지우기. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = connectors_write {
            let cw = harkroom_server::core::connectors_write::routes(
                harkroom_server::core::connectors_write::ConnectorsWriteState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(cw.router);
            core_routes.http.extend(cw.http);
            core_routes.sockets.extend(cw.sockets);
        }
        // S5.4 — API 연결 POST·PATCH(주소에 ASCII 밖 글자가 있으면 안에서 TS 로 넘긴다). 권한이 다 있을 때만.
        if let Some(write) = connectors_upsert {
            let cu = harkroom_server::core::connectors_upsert::routes(
                harkroom_server::core::connectors_upsert::ConnectorsUpsertState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(cu.router);
            core_routes.http.extend(cu.http);
            core_routes.sockets.extend(cu.sockets);
        }
        // S5.4 AC4 — 초대 쓰기(발급·취소·다시 보내기, 메일 포함). 권한이 다 있을 때만.
        if let Some(write) = invites_write {
            // TS `loadMailConfig` 와 같다: 칸이 하나도 없으면 메일 끔, 일부만 있으면 기동을 멈춘다.
            let mailer = match harkroom_server::core::invite_mail::load_mail_config(|k| {
                std::env::var(k).ok()
            })
            .and_then(|c| {
                c.map(|c| harkroom_server::core::invite_mail::Mailer::new(&c))
                    .transpose()
            }) {
                Ok(m) => m.map(std::sync::Arc::new),
                Err(e) => {
                    eprintln!("front: {e}");
                    std::process::exit(1);
                }
            };
            let iw = harkroom_server::core::invites_write::routes(
                harkroom_server::core::invites_write::InvitesWriteState {
                    read: state.pool.clone(),
                    write,
                    trust: state.trust.clone(),
                    mailer,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(iw.router);
            core_routes.http.extend(iw.http);
            core_routes.sockets.extend(iw.sockets);
        }
        // S5.4 — GET /agent/config. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = agent_config_write {
            let ac = harkroom_server::core::agent_config_read::routes(
                harkroom_server::core::agent_config_read::AgentConfigState {
                    read: state.pool.clone(),
                    shared: harkroom_server::core::agent_config_read::shared_pool(
                        &state.pool,
                        &write,
                    )
                    .await,
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ac.router);
            core_routes.http.extend(ac.http);
            core_routes.sockets.extend(ac.sockets);
        }
        // 공통 지시문 6줄. 권한이 다 있을 때만. 받기·미리보기까지 9줄.
        if let Some(write) = shared_instructions_write {
            let si = harkroom_server::core::shared_instructions::routes(
                harkroom_server::core::shared_instructions::SharedInstructionsState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(si.router);
            core_routes.http.extend(si.http);
            core_routes.sockets.extend(si.sockets);
        }
        // S5.4 AC4 — keys PUT·agent/activity 2줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = keys_activity_write {
            let ka = harkroom_server::core::account_keys_activity::routes(
                harkroom_server::core::account_keys_activity::KeysActivityState { write },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ka.router);
            core_routes.http.extend(ka.http);
            core_routes.sockets.extend(ka.sockets);
        }
        // S5.4 AU1 — 인증 가벼운 줄 4개. 권한이 다 있을 때만 — 아니면 TS 에 남는다(login·register 등은 언제나 TS).
        if let Some(write) = auth_light_write {
            let au = harkroom_server::core::auth_light::routes(
                harkroom_server::core::auth_light::AuthLightState {
                    read: state.pool.clone(),
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(au.router);
            core_routes.http.extend(au.http);
            core_routes.sockets.extend(au.sockets);
        }
        // S5.4 SE1 — 비밀 읽기·지우기 5줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다(목록·만들기·값·부여 주기·보기는 언제나 TS).
        // S5.4 SE2 — 비밀 부여. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = secret_grant_give {
            let sg = harkroom_server::core::secret_grant_give::routes(
                harkroom_server::core::secrets_read::SecretsReadState {
                    read: state.pool.clone(),
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(sg.router);
            core_routes.http.extend(sg.http);
            core_routes.sockets.extend(sg.sockets);
        }
        {
            let gp = harkroom_server::core::grant_pause_read::routes(
                harkroom_server::core::grant_pause_read::PausedState {
                    read: state.pool.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(gp.router);
            core_routes.http.extend(gp.http);
            core_routes.sockets.extend(gp.sockets);
        }
        if let Some(st) = secret_writes {
            let sw =
                harkroom_server::core::secret_writes::routes(st, auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(sw.router);
            core_routes.http.extend(sw.http);
            core_routes.sockets.extend(sw.sockets);
        }
        if let Some(st) = secret_reveal {
            let sr =
                harkroom_server::core::secret_reveal::routes(st, auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(sr.router);
            core_routes.http.extend(sr.http);
            core_routes.sockets.extend(sr.sockets);
        }
        if let Some(st) = agent_secret_reveal {
            let st = match &post_write {
                Some(w) => st.with_post(harkroom_server::core::msg_post::PostState {
                    read: state.pool.clone(),
                    write: w.clone(),
                    implicit_ok,
                }),
                None => st,
            };
            let ar = harkroom_server::core::agent_secret_reveal::routes(
                st,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ar.router);
            core_routes.http.extend(ar.http);
            core_routes.sockets.extend(ar.sockets);
        }
        if let Some(st) = agent_secret_create {
            // 만들기·회전 두 줄: 글 경로(소유자 알림)와 두 줄의 칸 권한이 다 있을 때만 — 아니면 TS 에 남는다.
            let st = match (&post_write, agent_secret_write_ok) {
                (Some(w), true) => st.with_post(harkroom_server::core::msg_post::PostState {
                    read: state.pool.clone(),
                    write: w.clone(),
                    implicit_ok,
                }),
                _ => st,
            };
            let sc = harkroom_server::core::agent_secret_create::routes(
                st,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(sc.router);
            core_routes.http.extend(sc.http);
            core_routes.sockets.extend(sc.sockets);
        }
        if let Some(write) = secrets_read_write {
            let se = harkroom_server::core::secrets_read::routes(
                harkroom_server::core::secrets_read::SecretsReadState {
                    read: state.pool.clone(),
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(se.router);
            core_routes.http.extend(se.http);
            core_routes.sockets.extend(se.sockets);
        }
        // S5.4 MI3 — 투영 설정 읽기 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다(PUT 은 언제나 TS).
        if settings_rest_on {
            let sr = harkroom_server::core::settings_rest::routes(
                harkroom_server::core::settings_rest::SettingsRestState {
                    read: state.pool.clone(),
                    // TS `config.avcsBaseUrl` 과 같이 원문(`?? null`) — 빈 문자열도 그대로 싣는다.
                    env_base_url: std::env::var("AVCS_BASE_URL").ok(),
                    write: settings_projection_write.clone(),
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(sr.router);
            core_routes.http.extend(sr.http);
            core_routes.sockets.extend(sr.sockets);
        }
        // env 정리 ⑤-a — 한도 설정 읽기(+ 쓰기 권한이 있으면 저장) 줄. 읽기 칸 권한이 있을 때만.
        if workspace_limits_on {
            let wl = harkroom_server::core::workspace_limits::routes(
                harkroom_server::core::workspace_limits::LimitsState {
                    read: state.pool.clone(),
                    write: workspace_limits_write.clone(),
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(wl.router);
            core_routes.http.extend(wl.http);
            core_routes.sockets.extend(wl.sockets);
        }
        // S5.4 TP1 — 계획판 읽기 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다(시작·관리자·자동 끄기·MCP 쓰기는 언제나 TS).
        if thread_plan_read_on {
            let tp = harkroom_server::core::thread_plan_read::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(tp.router);
            core_routes.http.extend(tp.http);
            core_routes.sockets.extend(tp.sockets);
        }
        // B1 — 작업 나무 읽기 1줄. 권한이 있을 때만.
        if work_read_on {
            let wr = harkroom_server::core::work::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(wr.router);
            core_routes.http.extend(wr.http);
            core_routes.sockets.extend(wr.sockets);
        }
        // S5.4 RD1 — 초대·API 연결 목록 읽기 2줄. 권한이 있을 때만 — 아니면 TS 에 남는다.
        if misc_reads_on {
            let mr = harkroom_server::core::misc_reads::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(mr.router);
            core_routes.http.extend(mr.http);
            core_routes.sockets.extend(mr.sockets);
        }
        // S5.4 CH2 — 읽음·미읽음 표시 2줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다(`PATCH /channels/{id}/pref` 는 언제나 TS).
        // S5.4 CH3b — 자동 멘션 걸기·풀기·문서 저장 3줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        // S5.4 CH4a — 채널 만들기·고치기 2줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다. `DELETE /channels/{id}` 는 언제나 TS(첨부 저장소가 TS 에만 있다).
        // S5.4 CH4b-1 — DM 열기 1줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = dm_open {
            let dm = harkroom_server::core::dm_open::routes(
                harkroom_server::core::dm_open::DmOpenState {
                    read: state.pool.clone(),
                    write,
                    get_dms: true,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(dm.router);
            core_routes.http.extend(dm.http);
            core_routes.sockets.extend(dm.sockets);
        }
        // S5.4 CH4b-2 — 멤버 넣기·빼기 2줄. 글 올리기 코어와 멤버 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = members_write {
            let cm = harkroom_server::core::channel_members::routes(
                harkroom_server::core::channel_members::MembersState {
                    post: harkroom_server::core::msg_post::PostState {
                        read: state.pool.clone(),
                        write,
                        implicit_ok,
                    },
                    trust: (*state.trust).clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(cm.router);
            core_routes.http.extend(cm.http);
            core_routes.sockets.extend(cm.sockets);
        }
        // CR2 — 스레드 자격 고르기/바꾸기(사람만).
        if let Some(write) = thread_credential {
            let tc = harkroom_server::core::thread_credential::routes(
                harkroom_server::core::thread_model_set::SetState {
                    post: harkroom_server::core::msg_post::PostState {
                        read: state.pool.clone(),
                        write,
                        implicit_ok,
                    },
                    trust: (*state.trust).clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(tc.router);
            core_routes.http.extend(tc.http);
            core_routes.sockets.extend(tc.sockets);
        }
        // S5.4 TM4 — 스레드 모델 지정 1줄. 오퍼레이터 코어·글 올리기 코어·권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = thread_model_set {
            let ts = harkroom_server::core::thread_model_set::routes(
                harkroom_server::core::thread_model_set::SetState {
                    post: harkroom_server::core::msg_post::PostState {
                        read: state.pool.clone(),
                        write,
                        implicit_ok,
                    },
                    trust: (*state.trust).clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ts.router);
            core_routes.http.extend(ts.http);
            core_routes.sockets.extend(ts.sockets);
        }
        // S5.4 TM2 — 스레드 모델 지정 풀기. 글 올리기 코어와 풀기 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = thread_model_clear.clone() {
            let tc = harkroom_server::core::thread_model_clear::routes(
                harkroom_server::core::thread_model_clear::ClearState {
                    post: harkroom_server::core::msg_post::PostState {
                        read: state.pool.clone(),
                        write,
                        implicit_ok,
                    },
                    trust: (*state.trust).clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(tc.router);
            core_routes.http.extend(tc.http);
            core_routes.sockets.extend(tc.sockets);
        }
        // S5.4 — `POST /agent/api-results`. 글 올리기 코어와 칸 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = api_results_write.clone() {
            let ar = harkroom_server::core::api_results::routes(
                harkroom_server::core::api_results::ApiResultsState {
                    post: harkroom_server::core::msg_post::PostState {
                        read: state.pool.clone(),
                        write,
                        implicit_ok,
                    },
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ar.router);
            core_routes.http.extend(ar.http);
            core_routes.sockets.extend(ar.sockets);
        }
        // S5.4 — `POST /agent/pr-watches/{id}/status`. 글 올리기 코어와 칸 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = pr_watch_status_write {
            let ps = harkroom_server::core::pr_watch_status::routes(
                harkroom_server::core::msg_post::PostState {
                    read: state.pool.clone(),
                    write,
                    implicit_ok,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ps.router);
            core_routes.http.extend(ps.http);
            core_routes.sockets.extend(ps.sockets);
        }
        // S5.4 — `POST /agent/merge-checks`·`/agent/merge-results`(부분). 오퍼레이터·모양 판정과 (권한이 있으면) 이른 거절만 Rust, 나머지는 TS 로 넘긴다.
        {
            let mk = harkroom_server::core::merge_checks::routes(
                merge_checks_deny.clone(),
                merge_checks_allow.clone(),
                merge_checks_card.clone(),
                merge_checks_approve.clone(),
                merge_checks_mandate,
                merge_checks_enforce,
                merge_results_read.clone(),
                merge_results_post.clone(),
                pr_watch_write.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(mk.router);
            core_routes.http.extend(mk.http);
            core_routes.sockets.extend(mk.sockets);
        }
        // S5.4 — `POST /agent/api-checks`(부분). 오퍼레이터·모양 판정과 (권한이 있으면) 임대 거절만 Rust, 나머지는 TS 로 넘긴다.
        {
            let ac = harkroom_server::core::api_checks::routes(
                api_checks_deny.clone(),
                api_checks_allow,
                api_results_write
                    .clone()
                    .map(|write| harkroom_server::core::msg_post::PostState {
                        read: state.pool.clone(),
                        write,
                        implicit_ok,
                    }),
                api_checks_bump,
                api_checks_secret,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ac.router);
            core_routes.http.extend(ac.http);
            core_routes.sockets.extend(ac.sockets);
        }
        // S5.4 TP3 — 계획 자동 진행 끄기. 글 올리기 코어와 끄기 칸 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        let plan_manager_post =
            thread_plan_auto_off
                .clone()
                .map(|write| harkroom_server::core::msg_post::PostState {
                    read: state.pool.clone(),
                    write,
                    implicit_ok,
                });
        if let Some(write) = thread_plan_auto_off {
            let pa = harkroom_server::core::thread_plan_auto_off::routes(
                harkroom_server::core::thread_plan_auto_off::AutoOffState {
                    post: harkroom_server::core::msg_post::PostState {
                        read: state.pool.clone(),
                        write,
                        implicit_ok,
                    },
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(pa.router);
            core_routes.http.extend(pa.http);
            core_routes.sockets.extend(pa.sockets);
        }
        // C8 — 스레드 이어 가기 사람 길(읽기·잇기·풀기). 잇기 쓰기 권한이 있을 때만.
        if let Some(write) = continuation_write.clone() {
            let cr = harkroom_server::core::thread_continuation::routes(
                harkroom_server::core::thread_continuation::ContinuationState {
                    write,
                    unlink: continuation_unlink.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(cr.router);
            core_routes.http.extend(cr.http);
            core_routes.sockets.extend(cr.sockets);
        }
        // 스레드 제목 — 사람이 고치기·비우기. 쓰기 권한이 있을 때만(없으면 라우트가 없다 → 앱은 연필을 숨기지 않고 실패를 알린다).
        if let Some(write) = title_write.clone() {
            let tr = harkroom_server::core::thread_title::routes(
                harkroom_server::core::thread_title::TitleState { write },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(tr.router);
            core_routes.http.extend(tr.http);
            core_routes.sockets.extend(tr.sockets);
        }
        // S5.4 TP4 — 계획 관리 에이전트 바꾸기. MCP 계획 쓰기(같은 쓰기 경로·같은 권한)가 켜졌을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = plan_write.clone() {
            let pm = harkroom_server::core::thread_plan_manager::routes(
                harkroom_server::core::thread_plan_manager::ManagerState {
                    write,
                    post: plan_manager_post.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(pm.router);
            core_routes.http.extend(pm.http);
            core_routes.sockets.extend(pm.sockets);
        }
        // S5.4 CT1 — 채널에 팀 넣기. 쓰기 풀에 칸 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = channel_team_add {
            let ta = harkroom_server::core::channel_team_add::routes(
                harkroom_server::core::channel_team_add::TeamAddState {
                    write,
                    trust: (*state.trust).clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ta.router);
            core_routes.http.extend(ta.http);
            core_routes.sockets.extend(ta.sockets);
        }
        if let Some(write) = channel_create_update {
            let cu = harkroom_server::core::channel_create_update::routes(
                harkroom_server::core::channel_create_update::CreateUpdateState {
                    read: state.pool.clone(),
                    write,
                    trust: (*state.trust).clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(cu.router);
            core_routes.http.extend(cu.http);
            core_routes.sockets.extend(cu.sockets);
        }
        if let Some((write, storage)) = channel_delete {
            let cd = harkroom_server::core::channel_delete::routes(
                harkroom_server::core::channel_delete::DeleteState {
                    read: state.pool.clone(),
                    write,
                    trust: (*state.trust).clone(),
                    storage,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(cd.router);
            core_routes.http.extend(cd.http);
            core_routes.sockets.extend(cd.sockets);
        }
        // 주소 단위(`upload:{ip}`·`login:{ip}` …)와 비밀번호 추측 표면(step-up·login)은 이 프로세스에서 리미터 하나를
        // 나눠 쓴다(키는 서로 다르다).
        let auth_limiter = std::sync::Arc::new(harkroom_server::rate_limit::RateLimiter::default());
        if let Some((write, storage, max_bytes)) = attachment_upload {
            let au = harkroom_server::core::attachment_upload::routes(
                harkroom_server::core::attachment_upload::UploadState {
                    write,
                    storage,
                    max_bytes,
                    limiter: auth_limiter.clone(),
                    trust: state.trust.clone(),
                    leak: agent_upload_leak.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(au.router);
            core_routes.http.extend(au.http);
            core_routes.sockets.extend(au.sockets);
        }
        if let Some((write, storage)) = avatar_write {
            let aw = harkroom_server::core::avatar_write::routes(
                harkroom_server::core::avatar_write::AvatarWriteState {
                    read: state.pool.clone(),
                    write,
                    storage,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(aw.router);
            core_routes.http.extend(aw.http);
            core_routes.sockets.extend(aw.sockets);
        }
        if let Some(storage) = workspace_icon {
            let wi = harkroom_server::core::avatar_read::icon_routes(
                harkroom_server::core::avatar_read::AvatarReadState {
                    read: state.pool.clone(),
                    storage,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(wi.router);
            core_routes.http.extend(wi.http);
            core_routes.sockets.extend(wi.sockets);
        }
        if let Some(storage) = avatar_read {
            let av = harkroom_server::core::avatar_read::routes(
                harkroom_server::core::avatar_read::AvatarReadState {
                    read: state.pool.clone(),
                    storage,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(av.router);
            core_routes.http.extend(av.http);
            core_routes.sockets.extend(av.sockets);
        }
        if let Some(storage) = attachment_download {
            let ad = harkroom_server::core::attachment_download::routes(
                harkroom_server::core::attachment_download::DownloadState {
                    read: state.pool.clone(),
                    storage,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ad.router);
            core_routes.http.extend(ad.http);
            core_routes.sockets.extend(ad.sockets);
        }
        if let Some((write, storage)) = attachment_preview {
            let ap = harkroom_server::core::attachment_preview::routes(
                harkroom_server::core::attachment_preview::PreviewState::new(
                    state.pool.clone(),
                    write,
                    storage,
                ),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ap.router);
            core_routes.http.extend(ap.http);
            core_routes.sockets.extend(ap.sockets);
        }
        if let Some(write) = auto_mention_doc {
            let am = harkroom_server::core::channel_auto_mention_doc::routes(
                harkroom_server::core::channel_auto_mention_doc::AutoMentionDocState {
                    read: state.pool.clone(),
                    write,
                    trust: (*state.trust).clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(am.router);
            core_routes.http.extend(am.http);
            core_routes.sockets.extend(am.sockets);
        }
        if let Some(write) = channel_read_write {
            let cr = harkroom_server::core::channel_read_write::routes(
                harkroom_server::core::channel_read_write::ReadWriteState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(cr.router);
            core_routes.http.extend(cr.http);
            core_routes.sockets.extend(cr.sockets);
        }
        // S5.4 CH3a — 핀·예약 글 쓰기 4줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = pins_sched {
            let ps = harkroom_server::core::channel_pins_sched::routes(
                harkroom_server::core::channel_pins_sched::PinsSchedState {
                    read: state.pool.clone(),
                    write,
                    trust: (*state.trust).clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ps.router);
            core_routes.http.extend(ps.http);
            core_routes.sockets.extend(ps.sockets);
        }
        // S5.4 — 로그인 ID 읽기 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다(재설정 코드 발급은 언제나 TS).
        if let Some(write) = account_login_ids_write {
            let li = harkroom_server::core::account_login_ids::routes(
                harkroom_server::core::account_login_ids::LoginIdsState {
                    read: state.pool.clone(),
                    write,
                    trust: state.trust.clone(),
                    once: Default::default(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(li.router);
            core_routes.http.extend(li.http);
            core_routes.sockets.extend(li.sockets);
        }
        // S5.4 — 초대 안내 페이지(`GET /join`). DB 를 쓰지 않아 코어 모드면 언제나 붙는다.
        {
            let jp = harkroom_server::core::join_page::routes(state.cors.clone());
            core_routes.router = core_routes.router.merge(jp.router);
            core_routes.http.extend(jp.http);
            core_routes.sockets.extend(jp.sockets);
        }
        // S5.4 — 재설정 코드 발급 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = account_reset_code_issue_write {
            let ri = harkroom_server::core::account_reset_code_issue::routes(
                harkroom_server::core::account_reset_code_issue::ResetCodeIssueState {
                    read: state.pool.clone(),
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ri.router);
            core_routes.http.extend(ri.http);
            core_routes.sockets.extend(ri.sockets);
        }
        // P4 — 부를 사람·대리 호출자 명단 4줄. 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = agent_invokers_write {
            let ai = harkroom_server::core::agent_invokers::routes(
                harkroom_server::core::agent_invokers::AgentInvokersState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ai.router);
            core_routes.http.extend(ai.http);
            core_routes.sockets.extend(ai.sockets);
        }
        let setting_revert_write = setting_delegate_write.clone();
        // 설정을 바꿔도 되는 에이전트의 지정 3줄과 변경 기록 2줄(324).
        if let Some(write) = setting_delegate_write {
            use harkroom_server::core::setting_log;
            let log = setting_log::routes(
                setting_log::LogState {
                    write: write.clone(),
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(log.router);
            core_routes.http.extend(log.http);
            core_routes.sockets.extend(log.sockets);
            let sd = harkroom_server::core::setting_delegate::routes(
                harkroom_server::core::setting_delegate::DelegateState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(sd.router);
            core_routes.http.extend(sd.http);
            core_routes.sockets.extend(sd.sockets);
        }
        // 에이전트의 역할 3줄(342).
        if let Some(write) = agent_role_write {
            let ar = harkroom_server::core::agent_role::routes(
                harkroom_server::core::setting_delegate::DelegateState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ar.router);
            core_routes.http.extend(ar.http);
            core_routes.sockets.extend(ar.sockets);
        }
        // S5.4 — 역할 바꾸기 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = account_role_write {
            let ar = harkroom_server::core::account_role::routes(
                harkroom_server::core::account_role::AccountRoleState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ar.router);
            core_routes.http.extend(ar.http);
            core_routes.sockets.extend(ar.sockets);
        }
        // 하네스 통과 기록의 목록과 거두기 — 관리자만.
        {
            use harkroom_server::core::harness_pass;
            let hp = harness_pass::routes(
                harness_pass::PassState {
                    read: state.pool.clone(),
                    write: state.write.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(hp.router);
            core_routes.http.extend(hp.http);
            core_routes.sockets.extend(hp.sockets);
        }
        // S5.4 — grant 거두기 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = account_grant_revoke_write {
            let need = harkroom_server::core::account_grants_expired::EXPIRED_GRANTS_PRIVILEGES;
            let clear_expired = match write::missing_in(&write, need, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: expired grants clear off — missing privileges {m:?}");
                    false
                }
                Err(_) => {
                    eprintln!("front: expired grants clear off — privilege check failed");
                    false
                }
            };
            let need = harkroom_server::core::account_grant_revoke::REVOKE_ONE_PRIVILEGES;
            let by_id = match write::missing_in(&write, need, &[]).await {
                Ok(m) if m.is_empty() => true,
                Ok(m) => {
                    eprintln!("front: grant revoke by id off — missing privileges {m:?}");
                    false
                }
                Err(_) => {
                    eprintln!("front: grant revoke by id off — privilege check failed");
                    false
                }
            };
            let gr = harkroom_server::core::account_grant_revoke::routes(
                harkroom_server::core::account_grant_revoke::AccountGrantRevokeState {
                    clear_expired,
                    by_id,
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(gr.router);
            core_routes.http.extend(gr.http);
            core_routes.sockets.extend(gr.sockets);
        }
        // S5.4 — 에이전트 만들기 앞단(`POST /accounts/agents`): 능력 판정만 Rust, 나머지는 안에서 TS 로.
        {
            use harkroom_server::core::agent_create as acm;
            let ac = acm::routes(
                acm::AgentCreateState {
                    pool: state.pool.clone(),
                    write: agent_create_write.clone(),
                    patch_write: agent_patch_write.clone(),
                    patch_rename: agent_patch_rename,
                    patch_disable: agent_patch_disable,
                    patch_codex_sandbox: agent_patch_codex_sandbox,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ac.router);
            core_routes.http.extend(ac.http);
            core_routes.sockets.extend(ac.sockets);
        }
        // S5.4 — grant 주기 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = account_grant_give_write {
            let gg = harkroom_server::core::account_grant_give::routes(
                harkroom_server::core::account_grant_give::AccountGrantGiveState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(gg.router);
            core_routes.http.extend(gg.http);
            core_routes.sockets.extend(gg.sockets);
        }
        // S5.4 — 자기 비밀번호 바꾸기 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = auth_password_write {
            let ap = harkroom_server::core::auth_password::routes(
                harkroom_server::core::auth_password::AuthPasswordState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ap.router);
            core_routes.http.extend(ap.http);
            core_routes.sockets.extend(ap.sockets);
        }
        // S5.4 — 재설정 코드 거두기 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다(발급은 언제나 TS).
        if let Some(write) = account_reset_code_revoke_write {
            let rc = harkroom_server::core::account_reset_code_revoke::routes(
                harkroom_server::core::account_reset_code_revoke::ResetCodeRevokeState {
                    read: state.pool.clone(),
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(rc.router);
            core_routes.http.extend(rc.http);
            core_routes.sockets.extend(rc.sockets);
        }
        // 외부 실행 에이전트의 입구. 전체 스위치는 요청마다 본다(꺼짐 404).
        if let Some(st) = external_bot {
            let x = harkroom_server::core::external_bot::routes(st);
            core_routes.router = core_routes.router.merge(x.router);
            core_routes.http.extend(x.http);
        }
        // S5.4 — 에이전트 지우기 1줄. 권한·저장소가 있을 때만 — 아니면 TS 에 남는다.
        if let Some((write, storage)) = agent_delete_write {
            let ad = harkroom_server::core::agent_delete::routes(
                harkroom_server::core::agent_delete::AgentDeleteState {
                    write,
                    storage,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ad.router);
            core_routes.http.extend(ad.http);
            core_routes.sockets.extend(ad.sockets);
        }
        // 외부 실행 에이전트 관리. 전체 스위치는 요청마다 본다(꺼짐 404).
        if let Some(st) = external_admin {
            let x =
                harkroom_server::core::external_admin::routes(st, auth.clone(), state.cors.clone());
            core_routes.router = core_routes.router.merge(x.router);
            core_routes.http.extend(x.http);
        }
        // X5a — 하네스 집합 설정 2줄. 권한이 있을 때만 — 없으면 404(앱은 절을 그리지 않는다).
        if let Some(write) = agent_harness_write {
            let ah = harkroom_server::core::agent_harness::routes(
                harkroom_server::core::agent_harness::AgentHarnessState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ah.router);
            core_routes.http.extend(ah.http);
            core_routes.sockets.extend(ah.sockets);
        }
        // S5.4 — 보관소 잠그기 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다(열기 POST 는 `step_up_open`).
        if let Some(write) = step_up_end_write {
            let su = harkroom_server::core::step_up_end::routes(
                harkroom_server::core::step_up_end::StepUpEndState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(su.router);
            core_routes.http.extend(su.http);
            core_routes.sockets.extend(su.sockets);
        }
        // S5.4 — 보관소 잠금 해제 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다.
        // 시도 상한(`stepUp:{accountId}`)은 이 프로세스의 리미터가 센다 — TS 리미터와 따로 센다. login·passwordReset·stepUp 의
        // 계정 단위 키는 같이 옮겨야 한다(login 은 아직 TS). 옮길 때 이 리미터 하나를 나눠 쓴다.
        // 리미터 `auth_limiter` 는 위(첨부 올리기 줄 앞)에서 만들었다.
        if let Some(write) = step_up_open_write {
            let so = harkroom_server::core::step_up_open::routes(
                harkroom_server::core::step_up_open::StepUpOpenState::new(
                    write,
                    state.trust.clone(),
                    auth_limiter.clone(),
                ),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(so.router);
            core_routes.http.extend(so.http);
            core_routes.sockets.extend(so.sockets);
        }
        // S5.4 — 로그인 1줄(주소 단위 `login:{ip}` 훅 포함). 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = auth_login_write {
            let al = harkroom_server::core::auth_login::routes(
                harkroom_server::core::auth_login::AuthLoginState {
                    write,
                    trust: state.trust.clone(),
                    limiter: auth_limiter.clone(),
                    dummy: std::sync::Arc::new(std::sync::OnceLock::new()),
                },
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(al.router);
            core_routes.http.extend(al.http);
            core_routes.sockets.extend(al.sockets);
        }
        // S5.4 — 가입 표면 3줄(주소 단위 `signup:{ip}` 훅 포함, 셋이 한 키). 권한이 있을 때만 — 아니면 셋 다 TS 에 남는다.
        if let Some(write) = auth_signup_write {
            let su = harkroom_server::core::auth_signup::routes(
                harkroom_server::core::auth_signup::AuthSignupState {
                    write,
                    trust: state.trust.clone(),
                    limiter: auth_limiter.clone(),
                },
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(su.router);
            core_routes.http.extend(su.http);
            core_routes.sockets.extend(su.sockets);
        }
        // S5.4 — 재설정 코드 쓰기 1줄(주소 단위 `passwordReset:{ip}` 훅 포함). 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = password_reset_use_write {
            let pr = harkroom_server::core::password_reset_use::routes(
                harkroom_server::core::password_reset_use::PasswordResetUseState {
                    write,
                    trust: state.trust.clone(),
                    limiter: auth_limiter.clone(),
                },
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(pr.router);
            core_routes.http.extend(pr.http);
            core_routes.sockets.extend(pr.sockets);
        }
        // S5.4 — 계정 권한 목록 읽기 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다(권한 주기 PUT 은 언제나 TS).
        if account_grants_read_on {
            let ag = harkroom_server::core::account_grants_read::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ag.router);
            core_routes.http.extend(ag.http);
            core_routes.sockets.extend(ag.sockets);
        }
        // S5.4 AC2 — 에이전트 기억 읽기 2줄. 권한이 있을 때만 — 아니면 TS 에 남는다(정리 후보·백그라운드 읽기는 언제나 TS).
        if agent_memory_read_on {
            let am = harkroom_server::core::agent_memory_read::routes(
                state.pool.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(am.router);
            core_routes.http.extend(am.http);
            core_routes.sockets.extend(am.sockets);
        }
        // S5.4 — 기억 정리 후보 1줄. 권한이 있을 때만 — 아니면 TS 에 남는다. JS 와 판정이 갈릴 본문이면 TS 로 넘긴다.
        if agent_memory_audit_read_on {
            let au = harkroom_server::core::agent_memory_audit_read::routes(
                harkroom_server::core::agent_memory_audit_read::AuditReadState {
                    read: state.pool.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(au.router);
            core_routes.http.extend(au.http);
            core_routes.sockets.extend(au.sockets);
        }
        // S5.4 AC3 — 기억 쓰기 다섯 줄 + 백그라운드 켜고 끄기. 권한이 다 있을 때만 — 아니면 TS 에 남는다(회차 되돌리기는 `bg_revert` 일 때만).
        if let Some(write) = agent_memory_write {
            let aw = harkroom_server::core::agent_memory_write::routes(
                harkroom_server::core::agent_memory_write::MemoryWriteState {
                    read: state.pool.clone(),
                    write,
                    trust: (*state.trust).clone(),
                    revert: bg_revert,
                    cleanup: memory_cleanup_settings,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(aw.router);
            core_routes.http.extend(aw.http);
            core_routes.sockets.extend(aw.sockets);
        }
        // S5.4 MS1 — 저장한 글 다섯 줄. 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = saved_write {
            let sv = harkroom_server::core::saved::routes(
                harkroom_server::core::saved::SavedState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(sv.router);
            core_routes.http.extend(sv.http);
            core_routes.sockets.extend(sv.sockets);
        }
        // C3a-2 — 지우기·「채널에도 보이기」 켜고 끄기. 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = delete_write {
            let del = harkroom_server::core::msg_delete::routes(
                harkroom_server::core::msg_delete::DeleteState {
                    read: state.pool.clone(),
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(del.router);
            core_routes.http.extend(del.http);
            core_routes.sockets.extend(del.sockets);
        }
        // C3a-3c — 글 고치기(`PATCH /channels/{id}/messages/{messageId}`). 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = edit_write {
            let edit = harkroom_server::core::msg_edit::routes(
                harkroom_server::core::msg_edit::EditState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(edit.router);
            core_routes.http.extend(edit.http);
            core_routes.sockets.extend(edit.sockets);
        }
        // C3b-1 — 선택 카드 답하기·닫기. 권한·머지 카드와 못 읽는 카드는 핸들러가 TS 로 넘긴다.
        let mcp_ask_write = ask_write.clone();
        // P3b-2 — 글 승인도 같은 결정 상태를 쓴다(아래 글 올리기 `RestState::chat`).
        let chat_ask = ask_write
            .clone()
            .map(|write| harkroom_server::core::ask::AskState {
                read: state.pool.clone(),
                write,
                deny: ask_deny.clone(),
                approve: ask_approve.clone(),
                owner_notice: ask_owner_notice.clone(),
            });
        if let Some(ask_state) = chat_ask.clone() {
            let ask = harkroom_server::core::ask::routes(
                ask_state.clone(),
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ask.router);
            core_routes.http.extend(ask.http);
            core_routes.sockets.extend(ask.sockets);
        }
        // 설정 변경 되돌리기 1줄과 스킬 이전 판 2줄(332).
        if let Some(write) = setting_revert_write {
            use harkroom_server::core::setting_revert;
            let back = setting_revert::routes(
                setting_revert::RevertState {
                    post: harkroom_server::core::msg_post::PostState {
                        read: state.pool.clone(),
                        write,
                        implicit_ok,
                    },
                    guard: leak_guard_any.clone(),
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(back.router);
            core_routes.http.extend(back.http);
            core_routes.sockets.extend(back.sockets);
        }
        // 설정 변경의 승인 카드 2줄(328).
        if let (Some(ask), Some(storage)) = (chat_ask.clone(), setting_card_storage) {
            use harkroom_server::core::setting_card;
            let post = harkroom_server::core::msg_post::PostState {
                read: state.pool.clone(),
                write: ask.write.clone(),
                implicit_ok,
            };
            let cards = setting_card::routes(
                setting_card::CardState {
                    ask,
                    post,
                    storage,
                    guard: leak_guard_any.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            setting_card::enable();
            core_routes.router = core_routes.router.merge(cards.router);
            core_routes.http.extend(cards.http);
            core_routes.sockets.extend(cards.sockets);
        }
        // C1c-1 — 글 올리기(`POST /channels/{id}/messages`). 맡지 않는 글은 핸들러가 읽은 바이트 그대로 TS 로 넘긴다.
        // C1c-4c — MCP `message.post` 는 같은 쓰기 풀에 principal 옮겨 적기 칸까지 있을 때만(위 `mcp_post_ok`).
        let mcp_post = post_write.clone().filter(|_| mcp_post_ok).map(|w| {
            std::sync::Arc::new(harkroom_server::core::msg_post::PostState {
                read: state.pool.clone(),
                write: w,
                implicit_ok,
            })
        });
        if let Some(write) = post_write {
            let post = harkroom_server::core::msg_post::routes(
                harkroom_server::core::msg_post::RestState {
                    post: harkroom_server::core::msg_post::PostState {
                        read: state.pool.clone(),
                        write,
                        implicit_ok,
                    },
                    // P3 — 작성창 칩(`agentModels`)은 스레드 모델 지정 코어가 붙었을 때만 Rust 가 맡는다.
                    models: rest_models_ok,
                    chat_decide: chat_decide_ok,
                    chat: chat_ask.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(post.router);
            core_routes.http.extend(post.http);
            core_routes.sockets.extend(post.sockets);
        }
        // C6a-1 — 인박스 읽음 표시. 쓰기 풀에 그 권한이 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = inbox_read_write {
            let ir = harkroom_server::core::inbox_read::routes(
                harkroom_server::core::inbox_read::InboxReadState { write },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(ir.router);
            core_routes.http.extend(ir.http);
            core_routes.sockets.extend(ir.sockets);
        }
        // C6b-2 — 턴 임대 발급·늘리기·끝내기. 자동화 회차 글(위임장 ⑤b)은 핸들러가 TS 로 넘긴다.
        if let Some(write) = lease_write {
            let leases = harkroom_server::core::turn_lease_routes::routes(
                harkroom_server::core::turn_lease_routes::LeaseState {
                    write,
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(leases.router);
            core_routes.http.extend(leases.http);
            core_routes.sockets.extend(leases.sockets);
        }
        // C6a-2 — 스레드 처리 상태. 쓰기 풀에 그 권한이 다 있을 때만 — 아니면 TS 에 남는다.
        if let Some(write) = inbox_thread_write {
            let it = harkroom_server::core::inbox_thread::routes(
                harkroom_server::core::inbox_thread::InboxThreadState {
                    read: state.pool.clone(),
                    write,
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(it.router);
            core_routes.http.extend(it.http);
            core_routes.sockets.extend(it.sockets);
        }
        // C4a-1 — `POST /mcp`. 에이전트 게이트·본문 한도(TS 와 같다) 뒤, Rust 가 답하는 읽기 도구(C4a-3)가 아니면 원래 바이트를 TS 로 투명 전달한다.
        // `turn.cancel` 이 쓸 릴레이 코어 — 릴레이 줄(아래)에서 채운다.
        let relay_cell: std::sync::Arc<
            std::sync::OnceLock<std::sync::Arc<harkroom_server::core::relay_routes::RelayCore>>,
        > = Default::default();
        // P2 — 릴레이 줄이 만드는 presence 를 `/mcp` 입장 확인도 쓴다(비어 있으면 TS `/mcp/admit`).
        let presence_cell: std::sync::Arc<
            std::sync::OnceLock<std::sync::Arc<harkroom_server::core::relay_live::PresenceMark>>,
        > = Default::default();
        let mcp = harkroom_server::core::mcp::route::routes(
            state.pool.clone(),
            // C4b — 도구 묶음마다 그 권한이 다 있는 쓰기 풀일 때만 Rust 가 답한다(리액션 · inbox.read ·
            // 선택 카드 → `message.askBundleResolve` · 묶음 푸시 권한까지 있으면 `message.askBundle`(있던 묶음) · delegation.close · 권한 좁히기 · thread.note · 기억).
            harkroom_server::core::mcp::writes::McpWrites {
                react: mcp_react_write,
                inbox: inbox_write,
                bg: bg_write,
                ask: mcp_ask_write,
                bundle: bundle_write,
                bg_complete: bg_complete_write,
                bg_write: bg_mem_write,
                delegation: mcp_deleg_write,
                grant: grant_write,
                note: note_write,
                decision: decision_write,
                fact: fact_write,
                title: title_write.clone(),
                continuation: continuation_write,
                switch_trial: switch_trial_write,
                plan_read: thread_plan_read_on,
                plan_write,
                plan_auto_off: plan_manager_post.clone().map(std::sync::Arc::new),
                plan_auto: plan_manager_post
                    .clone()
                    .filter(|_| plan_auto_ok)
                    .map(std::sync::Arc::new),
                pr_watch: pr_watch_write,
                automation: automation_write,
                automation_run: automation_run_write,
                runner_version: runner_version_write,
                runner_device: runner_device_write,
                inbox_lease: inbox_lease_write,
                inbox_poll_write,
                inbox_hub: Some(core.hub.clone()),
                grant_delegate: grant_delegate_write,
                memory: mem_write,
                memory_body: mem_body_write,
                delegate: mcp_post.clone().filter(|_| mcp_delegate_ok),
                wake: mcp_post.clone().filter(|_| mcp_wake_ok),
                skill: mcp_post.clone().filter(|_| mcp_skill_ok),
                artifact: mcp_post
                    .clone()
                    .filter(|_| mcp_artifact_ok)
                    .zip(artifact_storage)
                    .map(|(post, storage)| {
                        std::sync::Arc::new(
                            harkroom_server::core::mcp::artifact_publish::ArtifactWrite {
                                post,
                                storage,
                                revise: mcp_artifact_revise,
                                cover: mcp_artifact_cover,
                                inline: mcp_artifact_inline,
                            },
                        )
                    }),
                post: mcp_post,
                relay_moved: operator_on,
                relay: relay_cell.clone(),
                leak: leak_guard_any,
                presence: presence_cell.clone(),
            },
            auth.clone(),
            state.cors.clone(),
        );
        core_routes.router = core_routes.router.merge(mcp.router);
        core_routes.http.extend(mcp.http);
        core_routes.sockets.extend(mcp.sockets);
        if let Some(write) = operator_write {
            // C2a — 오퍼레이터 소켓·REST. 허브는 프로세스에 하나이고 C2b~C5 의 소비자가 같은 것을 받는다.
            let op_hub = harkroom_server::core::operator_hub::OperatorHub::new();
            // 라우터 밖 루프(「집을 러너 없음」 글)가 박동의 디스크 여유를 읽는다.
            harkroom_server::core::operator_hub::set_process_hub(op_hub.clone());
            let operators = harkroom_server::core::operator::OperatorCore::new(
                state.pool.clone(),
                write.clone(),
                state.trust.clone(),
                core.hub.clone(),
                op_hub.clone(),
                harkroom_server::core::operator::OpTiming::from_env(),
            );
            direct_parts = Some((state.pool.clone(), write.clone(), core.hub.clone()));
            // 폰의 기기 키. 권한이 모자라면 이 라우트만 503 이다(`session_device_key.rs`).
            let phones = harkroom_server::core::session_device_key::routes(
                harkroom_server::core::session_device_key::SessionKeyState {
                    write: write.clone(),
                    trust: state.trust.clone(),
                },
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(phones.router);
            core_routes.http.extend(phones.http);
            core_routes.sockets.extend(phones.sockets);
            let op = harkroom_server::core::operator::routes(
                operators,
                auth.clone(),
                state.cors.clone(),
            );
            core_routes.router = core_routes.router.merge(op.router);
            core_routes.http.extend(op.http);
            core_routes.sockets.extend(op.sockets);
            // P4-5 — `DELETE /accounts/me` 는 이 허브로 폐기한 오퍼레이터를 끊는다. 권한이 모자라면 AC5 안전판(503)이 대신 선다
            // (TS 허브는 비어 있어 TS 줄로 돌리지 않는다).
            if let Some((write, storage)) = account_delete_write {
                let ad = harkroom_server::core::account_delete::routes(
                    harkroom_server::core::account_delete::AccountDeleteState {
                        write,
                        storage,
                        trust: state.trust.clone(),
                        limiter: auth_limiter.clone(),
                        op_hub: op_hub.clone(),
                    },
                    auth.clone(),
                    state.cors.clone(),
                );
                core_routes.router = core_routes.router.merge(ad.router);
                core_routes.http.extend(ad.http);
                core_routes.sockets.extend(ad.sockets);
            } else {
                let guard =
                    harkroom_server::core::operator_guard::routes(auth.clone(), state.cors.clone());
                core_routes.router = core_routes.router.merge(guard.router);
                core_routes.http.extend(guard.http);
            }
            // C6c-3 — 에이전트 릴레이(`/agent-sessions*`·`/agent-attach`). 러너 소켓이 이 허브에 붙으므로 오퍼레이터와 **함께만** 옮긴다.
            {
                use harkroom_server::core::{
                    relay, relay_attention, relay_link, relay_live, relay_routes, turn_settle,
                };
                let hub = relay::RelayHub::new(Some(relay_attention::attention_hook(
                    state.pool.clone(),
                    write.clone(),
                )));
                relay::set_process_relay(hub.clone());
                let presence = relay_live::PresenceMark::new(
                    write.clone(),
                    Some(relay_attention::online_hook(write.clone())),
                    relay_live::LiveOpts::default().on_error,
                );
                // ⓖ — offline 은 스윕이 낸다(TS `startSweep`). 프로세스와 함께 산다.
                presence.start_sweep();
                let _ = presence_cell.set(presence.clone());
                let link = relay_link::RelayLink::spawn(
                    hub,
                    op_hub,
                    relay_link::db_assign_check(state.pool.clone()),
                    relay_live::link_hooks(relay_live, Some(presence)),
                );
                relay_link::set_process_link(link.clone());
                let rc = relay_routes::RelayCore::new(
                    state.pool.clone(),
                    write.clone(),
                    state.trust.clone(),
                    link,
                    core.allowed_origins.clone(),
                    harkroom_server::core::ws::Timing::from_env(),
                    turn_settle::settle_hook(write),
                );
                let _ = relay_cell.set(rc.clone());
                let r = relay_routes::routes(rc, auth, state.cors.clone());
                core_routes.router = core_routes.router.merge(r.router);
                core_routes.http.extend(r.http);
                core_routes.sockets.extend(r.sockets);
            }
        }
        // CI 대조 시험이 이 줄을 읽어 여기 적힌 **모든** HTTP 줄의 CORS(본 요청·프리플라이트)를 TS 와 맞춰 본다(`route_table.rs`).
        eprintln!(
            "front: rust core routes {:?} sockets {:?}",
            core_routes.http, core_routes.sockets
        );
        // 코어 줄과 같은 경로의 다른 메서드(예: 코어 `GET /channels/{id}/messages` 옆 TS `POST`)는 TS 로 — 405 가 나지 않게.
        harkroom_server::route_table::ts_fallback(core_routes.router, state.cors.clone())
    };
    eprintln!(
        "front: core {}",
        if operator_on {
            "rust (/ws, /ws-ticket, /operator, /operators*, /agent-sessions*, /agent-attach)"
        } else {
            "rust (/ws, /ws-ticket; operator off)"
        }
    );
    let moved: Vec<routes::Moved> = routes::MOVED
        .iter()
        .copied()
        .filter(|m| !(dm_core_on && m.key == "GET /dms"))
        .collect();
    let cors_all = state.cors.clone();
    let app = routes::router(state, &moved);
    let app = core_router.merge(app);
    // 모든 경로의 CORS 프리플라이트를 앞단이 답한다(옮긴 줄 옆의 TS 메서드·TS 에만 있는 경로 포함) — TS 를 끄면 남을 OPTIONS 길을 닫는다.
    let app = app.layer(axum::middleware::from_fn_with_state(
        cors_all,
        harkroom_server::cors::preflight_layer,
    ));
    // 요청 수·지연(s39 A) — 합친 뒤 맨 바깥에 한 번. `Router::layer` 는 경로마다 감싸므로 맞은 틀(`MatchedPath`)이 보인다.
    let app = app.layer(axum::middleware::from_fn(
        harkroom_server::http_metrics::observe,
    ));
    // C5b — 서버 루프(예약 깨움 등). 여러 벌이 떠도 advisory lock 으로 한 tick 만 돈다(`loops.rs`).
    // 스위치와 프로세스 허브를 모두 맞춘 뒤, 요청을 받기 전에 띄운다. 위에서 새로 켜는 것은 이 줄보다 앞에 둔다(`startup_order_tests`).
    if has_write {
        spawn_loops(embedder, search_worker).await;
    }
    if let Some((gate, post)) = switch_trial_loop {
        harkroom_server::loops::switch_trial::spawn(gate, post);
    }
    let listener = tokio::net::TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], port)))
        .await
        .expect("bind");
    // N4-6 — 닫힌 위임의 늦은 결과 글 알림 스위치(`HARKROOM_LATE_REPORT_NOTIFY`, 기본 꺼짐). 켜졌을 때만 한 줄.
    match harkroom_server::core::late_report::mode() {
        harkroom_server::core::late_report::Mode::On => eprintln!("front: late report notify on"),
        harkroom_server::core::late_report::Mode::Shadow => {
            eprintln!("front: late report notify shadow")
        }
        harkroom_server::core::late_report::Mode::Off => {}
    }
    // F1c-3 — 목적 닫기 연쇄 그림자 셈 스위치(`HARKROOM_ROOT_CASCADE`, 기본 꺼짐). `on` 도 그림자다. 켜졌을 때만 한 줄.
    if harkroom_server::core::root_cascade::mode()
        == harkroom_server::core::root_cascade::Mode::Shadow
    {
        eprintln!("front: root cascade shadow");
    }
    // MG1 — 검토 판정 기록 스위치(`HARKROOM_MERGE_SCOPE`, 기본 꺼짐). 켜졌을 때만 한 줄.
    match harkroom_server::core::review_verdict::mode() {
        harkroom_server::core::review_verdict::Mode::On => eprintln!("front: merge scope on"),
        harkroom_server::core::review_verdict::Mode::Shadow => {
            eprintln!("front: merge scope shadow")
        }
        harkroom_server::core::review_verdict::Mode::Off => {}
    }
    // s245 한도 대기 스위치(`HARKROOM_QUOTA_WAIT`, 기본 꺼짐) — 꺼져 있어도 한 줄(운영에서 방식을 로그로 확인한다).
    eprintln!(
        "front: quota wait {}",
        harkroom_server::core::quota_wait::switch_for(None)
            .0
            .label()
    );
    // 오퍼레이터 직접 연결 입구 — 중계 주소가 있고 오퍼레이터 표면이 이 프로세스에 섰을 때만.
    let entrance = match (direct_cfg, direct_parts) {
        (Some(cfg), Some((pool, write, hub))) => {
            use harkroom_server::direct;
            match direct::start(
                cfg,
                app.clone(),
                pool,
                write,
                hub.subscribe(),
                direct::Timing::default(),
            )
            .await
            {
                Ok(e) => {
                    direct::set_process_info(e.info.clone());
                    eprintln!("front: direct entrance on");
                    Some(e)
                }
                Err(e) => {
                    eprintln!("front: refusing to start - {e}");
                    std::process::exit(1);
                }
            }
        }
        (Some(_), None) => {
            eprintln!("front: direct entrance off - operator routes are not on this server");
            None
        }
        (None, _) => None,
    };
    eprintln!("front: listening on :{port}");
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        shutdown().await;
        if let Some(e) = entrance {
            e.close().await;
        }
    })
    .await
    .expect("serve");
}

/// 쓰기 풀에 Rust 가 맡을 길의 권한(GRANT)이 빠졌다. 기본은 예전대로 그 길을 TS 로 넘긴다(TS 운영에 영향 없음).
/// `HARKROOM_REQUIRE_GRANTS=1` 이면 넘기지 않고 기동을 거절한다(exit 1) — 배포가 GRANT 를 덜 깐 것을 조용히 TS 로 덮지 않으려면 켠다.
/// 클레임 토큰 해시를 심는다. 연결·넣기가 실패하면 기동을 거절한다(TS 도 기동 때 던진다) — 심기지 않은 채 뜨면
/// 새 워크스페이스의 `POST /claim` 이 늘 404 가 되고, 그것이 주인이 가져가려 할 때까지 드러나지 않는다.
fn seeded_or_exit(res: Result<bool, sqlx::Error>) {
    match res {
        Ok(true) => eprintln!("front: claim token seeded"),
        Ok(false) => eprintln!("front: claim token already present — left as is"),
        Err(e) => {
            eprintln!(
                "front: refusing to start — claim token seed failed ({})",
                e.as_database_error()
                    .and_then(|d| d.code().map(|c| c.into_owned()))
                    .unwrap_or_else(|| "io".into())
            );
            std::process::exit(1);
        }
    }
}

/// 마이그레이션을 이 프로세스가 돌리지 않았으면 쓰기 풀로 심는다. 쓰기 풀이 없거나 [`claim_seed::CLAIM_SEED_PRIVILEGES`] 가
/// 모자라면 심지 않고 크게 남긴다 — 그동안은 TS 가 기동 때 심는다(`HARKROOM_REQUIRE_GRANTS=1` 이면 기동 거절).
async fn seed_claim_with_write_pool(write: Option<&sqlx::PgPool>, hash: &str) {
    let Some(w) = write else {
        eprintln!("front: claim token NOT seeded — no write pool (TS server still seeds it)");
        return;
    };
    match write::missing_in(w, claim_seed::CLAIM_SEED_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => seeded_or_exit(claim_seed::seed(w, hash).await),
        Ok(m) => {
            eprintln!("front: claim token NOT seeded — missing privileges {m:?}");
            refuse_missing_grants(&m);
        }
        Err(e) => {
            eprintln!(
                "front: claim token NOT seeded — privilege check failed ({})",
                db_trace::kind(&e)
            );
        }
    }
}

fn refuse_missing_grants(missing: &[String]) {
    if !require_grants(std::env::var("HARKROOM_REQUIRE_GRANTS").ok().as_deref()) {
        return;
    }
    eprintln!(
        "front: refusing to start — missing privileges {missing:?} (HARKROOM_REQUIRE_GRANTS=1; unset it to start with those routes closed instead)"
    );
    std::process::exit(1);
}

fn require_grants(v: Option<&str>) -> bool {
    matches!(v, Some("1" | "true"))
}

/// `DATABASE_WRITE_URL` 이 있으면 쓰기 풀([`WRITE_POOL_CONNECTIONS`])을 연다. 연결이 안 되거나 [`write::REQUIRED_PRIVILEGES`]·관계 함수의 권한 중 빠진 것이 있으면
/// 쓰는 줄을 켜지 않는다(`None`) — 반쯤 되는 쓰기보다 TS 로 넘기는 편이 안전하다. 읽는 줄은 그대로 뜬다.
async fn open_write_pool() -> Option<sqlx::PgPool> {
    let url = std::env::var("DATABASE_WRITE_URL")
        .ok()
        .filter(|u| !u.is_empty())?;
    // 인증 기록은 이 풀을 기다리지 않는다(`auth::record` 가 응답 뒤로 돌린다). P4a, security 가용성 권고.
    let opts = db_trace::options(&url, "hk-write");
    let pool = match async {
        db_trace::with_work(request_pool_options(WRITE_POOL_CONNECTIONS), "hk-write")
            .connect_with(opts?)
            .await
    }
    .await
    {
        Ok(p) => p,
        Err(e) => {
            eprintln!(
                "front: write pool off — connect failed ({})",
                db_trace::kind(&e)
            );
            return None;
        }
    };
    // 호출 게이트가 관계 함수로 판정한다(`core/use_relation.rs`) — 함수나 읽기 권한이 없으면 부름이 모두 오류가 되므로 여기서 같이 본다.
    let missing = async {
        let mut m = write::missing_privileges(&pool).await?;
        m.extend(harkroom_server::core::use_relation::missing(&pool).await?);
        Ok::<_, sqlx::Error>(m)
    };
    match missing.await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: write pool on");
            enable_lossy(&url).await;
            enable_measure(&pool).await;
            enable_work_cost(&pool).await;
            enable_work_shadow(&pool).await;
            enable_turn_end_judge(&pool).await;
            enable_work_run(&pool).await;
            enable_path_wait(&pool).await;
            enable_delegation_queue(&pool).await;
            enable_device_allow(&pool).await;
            enable_secret_device(&pool).await;
            enable_thread_home(&pool).await;
            enable_gate_shadow(&pool).await;
            // 줄에서 셈한 도는 기기를 지금과 견줘 적기만 한다 — 문지기 스위치(gate_on)를 읽으므로 그 뒤에.
            harkroom_server::core::run_device_shadow::spawn(pool.clone()).await;
            enable_work_route(&pool).await;
            enable_objective(&pool).await;
            enable_piece_verdict(&pool).await;
            enable_ledger_mandate(&pool).await;
            enable_auth_work_shadow(&pool).await;
            enable_lease_work_gap(&pool).await;
            enable_merge_work(&pool).await;
            enable_merge_asked_shadow(&pool).await;
            enable_merge_asked(&pool).await;
            check_use_grant_revoke(&pool).await;
            Some(pool)
        }
        Ok(m) => {
            eprintln!("front: write pool off — missing privileges {m:?}");
            refuse_missing_grants(&m);
            None
        }
        Err(e) => {
            eprintln!(
                "front: write pool off — privilege check failed ({})",
                db_trace::kind(&e)
            );
            None
        }
    }
}

/// 관계 함수를 읽기 풀에서도 부를 수 있나 — 그림 단추·체크와 `agent.call` 의 앞 판정은 읽기 역할로 호출 게이트를 부른다.
/// 쓰기 풀의 확인([`open_write_pool`])은 쓰기 역할만 본다.
async fn check_relation_read(pool: &sqlx::PgPool) {
    match harkroom_server::core::use_relation::missing(pool).await {
        Ok(m) if m.is_empty() => eprintln!("front: relation read on"),
        Ok(m) => {
            eprintln!("front: relation read — read role is missing privileges {m:?}");
            refuse_missing_grants(&m);
        }
        Err(e) => eprintln!(
            "front: relation read — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// 사용 허용 정리(`core/use_grant_revoke.rs`)의 권한을 기록한다. 모자라도 라우트는 그대로 뜬다 — 고칠 줄이 있는 요청만 오류로 되돌아간다.
/// 허용 쓰기(`core/use_grant_write.rs`)는 정리 권한까지 다 있을 때만 켠다.
async fn check_use_grant_revoke(pool: &sqlx::PgPool) {
    use harkroom_server::core::use_grant_revoke::USE_GRANT_REVOKE_PRIVILEGES;
    use harkroom_server::core::use_grant_write;
    match use_grant_write::missing(pool).await {
        Ok(m) if m.is_empty() => {
            use_grant_write::enable();
            eprintln!("front: use grant write on");
        }
        Ok(m) => eprintln!("front: use grant write off — missing {m:?}"),
        Err(e) => eprintln!(
            "front: use grant write off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
    match write::missing_in(pool, USE_GRANT_REVOKE_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => eprintln!("front: use grant revoke on"),
        Ok(m) => eprintln!("front: use grant revoke — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: use grant revoke — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// V9a — 작업별 비용을 쓰는 때 합산한다(`work_cost_turn`·`work_cost`). 권한이 모자라면 켜지 않는다(합산만 빠지고 나머지는 그대로).
/// 켜지면 배경에서 한 번 따라잡는다 — 첫 기동의 옛 줄 되채움과, 꺼져 있던 동안 빠진 줄.
async fn enable_work_cost(pool: &sqlx::PgPool) {
    use harkroom_server::core::work_cost;
    match write::missing_in(pool, work_cost::WORK_COST_WRITE_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: work cost write on");
            work_cost::enable(pool.clone());
            work_cost::catch_up_in_background();
        }
        Ok(m) => eprintln!("front: work cost write off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: work cost write off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// 잃어도 되는 쓰기의 풀([`harkroom_server::lossy`]). 못 열면 전처럼 쓰기 풀로 쓴다.
async fn enable_lossy(url: &str) {
    match harkroom_server::lossy::open(url).await {
        Ok(p) => {
            harkroom_server::lossy::enable(p);
            eprintln!("front: lossy write pool on");
        }
        Err(e) => eprintln!(
            "front: lossy write pool off — connect failed ({}); these writes share the write pool",
            db_trace::kind(&e)
        ),
    }
}

/// A1 측정 — 기준선 기록(`measure_event`). 권한이 모자라면 켜지 않는다(기록만 빠지고 나머지는 그대로). 루프가 꺼져 있어도 켠다.
async fn enable_measure(pool: &sqlx::PgPool) {
    match write::missing_in(
        pool,
        harkroom_server::core::measure::MEASURE_PRIVILEGES,
        &[],
    )
    .await
    {
        Ok(m) if m.is_empty() => {
            eprintln!("front: measure on");
            harkroom_server::core::measure::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: measure off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: measure off — privilege check failed: {e}"),
    }
}

/// D1 그림자 — 위임마다 하위 작업 행(`work`). 권한이 모자라면 켜지 않는다(기록만 빠지고 나머지는 그대로).
async fn enable_work_shadow(pool: &sqlx::PgPool) {
    use harkroom_server::core::work_shadow;
    match write::missing_in(
        pool,
        work_shadow::WORK_SHADOW_PRIVILEGES,
        harkroom_server::core::work::WORK_SEQUENCE_PRIVILEGES,
    )
    .await
    {
        Ok(m) if m.is_empty() => {
            eprintln!("front: work shadow on");
            work_shadow::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: work shadow off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: work shadow off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// F1e-2 그림자 — 스레드 임대를 잡을 때 「경로가 겹쳐 순서를 기다렸을 것」을 기록만 한다(`core/path_wait.rs`).
/// 스위치가 꺼져 있거나 권한이 모자라면 켜지 않는다 — 스레드 임대는 그대로 돈다.
async fn enable_path_wait(pool: &sqlx::PgPool) {
    use harkroom_server::core::path_wait;
    if !path_wait::switch_from_env() {
        return;
    }
    match write::missing_in(pool, path_wait::PATH_WAIT_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: path wait shadow on (records only)");
            path_wait::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: path wait shadow off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: path wait shadow off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// DQ1 그림자 — 같은 담당을 다시 불러 앞 의무가 대체될 때 「열린 의무였나·턴이 돌고 있었나」를 기록만 한다
/// (`core/delegation_queue.rs`). 권한이 모자라면 기록하지 않는다 — 위임은 그대로 선다. 스위치(등록부 `HARKROOM_DELEGATION_QUEUE`)는
/// 부름마다 읽는다(스위치 표로 실행 중에 바뀔 수 있어 기동 때 가르지 않는다).
async fn enable_delegation_queue(pool: &sqlx::PgPool) {
    use harkroom_server::core::delegation_queue;
    match write::missing_in(pool, delegation_queue::DELEGATION_QUEUE_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!(
                "front: delegation queue record ready (switch now: {})",
                harkroom_server::core::switches::read(
                    &harkroom_server::core::switches::DELEGATION_QUEUE
                )
            );
            delegation_queue::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: delegation queue shadow off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: delegation queue shadow off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// I2d 턴 ↔ 작업 잇기 — 임대가 설 때 잡은 줄에 턴을 적고(잡기 권한이 있을 때), 뿌리 작업을 `running`·`waiting` 으로
/// 옮긴다(스위치 `HARKROOM_WORK_RUN`, 기본 꺼짐). 권한이 모자란 쪽은 켜지 않는다(나머지는 그대로 돈다).
async fn enable_work_run(pool: &sqlx::PgPool) {
    use harkroom_server::core::{work, work_claim, work_run};
    let has = |m: Result<Vec<String>, sqlx::Error>, what: &str| match m {
        Ok(m) if m.is_empty() => true,
        Ok(m) => {
            eprintln!("front: {what} off — missing privileges {m:?}");
            false
        }
        Err(_) => {
            eprintln!("front: {what} off — privilege check failed");
            false
        }
    };
    let note = has(
        write::missing_in(pool, work_claim::WORK_CLAIM_PRIVILEGES, &[]).await,
        "work claim turn note",
    );
    let run = work_run::switch_from_env()
        && has(
            write::missing_in(
                pool,
                work_run::WORK_RUN_PRIVILEGES,
                work::WORK_SEQUENCE_PRIVILEGES,
            )
            .await,
            "work run state",
        );
    if run || note {
        eprintln!(
            "front: work run — state moves {} · claim turn note {}",
            if run { "on" } else { "off" },
            if note { "on" } else { "off" }
        );
        work_run::enable(pool.clone(), run, note);
    }
}

/// LP2 목적 루프 — 스위치(`HARKROOM_OBJECTIVE_LOOP`, 기본 off)와 권한이 맞을 때만 켠다. 턴 끝 판정이 켜진 뒤에 부른다.
/// `on` 인데 쓰기 권한이 모자라면 `shadow` 로 돈다. 읽기 권한(회차 칸 = 마이그레이션 207)도 없으면 켜지 않는다(나머지는 그대로).
async fn enable_objective_loop(pool: &sqlx::PgPool) {
    use harkroom_server::core::objective_loop as ol;
    let switch = ol::switch_from_env();
    if switch == ol::Switch::Off {
        return;
    }
    // N8b — `on` 을 골랐는데 권한이 모자라 `on` 으로 서지 못하면 크게 알리고, 보통 글만으로 뿌리 작업을 닫는 옛 규칙으로 몰래
    // 돌아가지 않는다(`ol::mark_demoted`). 명시한 `shadow` 는 지금 규칙 그대로다.
    let demote = |why: &str| {
        if switch == ol::Switch::On {
            eprintln!(
                "front: WARNING objective loop requested on but not running on ({why}) — answered replies will not close root work; grant the privileges or set {}=shadow|off",
                ol::SWITCH_ENV
            );
            ol::mark_demoted();
        }
    };
    let reads = [
        harkroom_server::core::loop_shadow::LOOP_SHADOW_PRIVILEGES,
        ol::LOOP_PRIVILEGES,
    ]
    .concat();
    match write::missing_in(pool, &reads, &[]).await {
        Ok(m) if m.is_empty() => {}
        Ok(m) => {
            eprintln!("front: objective loop off — missing privileges {m:?}");
            demote("missing read privileges");
            return;
        }
        Err(_) => {
            eprintln!("front: objective loop off — privilege check failed");
            demote("privilege check failed");
            return;
        }
    }
    let mut post = None;
    if switch == ol::Switch::On {
        let needed = [
            harkroom_server::core::msg_post::MESSAGE_POST_PRIVILEGES,
            ol::LOOP_ON_PRIVILEGES,
        ]
        .concat();
        match write::missing_in(pool, &needed, &[]).await {
            Ok(m) if m.is_empty() => {
                post = Some(harkroom_server::core::msg_post::PostState {
                    read: pool.clone(),
                    write: pool.clone(),
                    implicit_ok: false,
                });
            }
            Ok(m) => {
                eprintln!("front: objective loop stays shadow — missing privileges {m:?}");
                demote("missing write privileges");
            }
            Err(_) => {
                eprintln!("front: objective loop stays shadow — privilege check failed");
                demote("privilege check failed");
            }
        }
    }
    // LP3 헛돎 멈춤 — `on` 이고 멈춤 권한(작업 닫기·사건·카드 푸시·카드 답)이 있을 때만. (회차 수·진전 없는 회차 수로 멈추는 트리거는 걷었다 — 옛 카드의 답 길만 쓴다.)
    let mut stall = false;
    if post.is_some() {
        let needed = [
            harkroom_server::core::objective_stall::STALL_PRIVILEGES,
            harkroom_server::core::permission_card::LINK_PUSH_PRIVILEGES,
            harkroom_server::core::ask::ASK_PRIVILEGES,
        ]
        .concat();
        match write::missing_in(pool, &needed, &[]).await {
            Ok(m) if m.is_empty() => stall = true,
            Ok(m) => eprintln!("front: objective loop stall stop off — missing privileges {m:?}"),
            Err(_) => eprintln!("front: objective loop stall stop off — privilege check failed"),
        }
    }
    // FX1b 위임자 알림 — 멈춤을 하고 알림 권한(작업 행 잠금·알린 사건·위임 읽기·inbox 줄·신호)이 있을 때만. 없으면 위임받은 작업은 알림 없이 멈춘다.
    let mut notice = false;
    if stall {
        use harkroom_server::core::objective_stall as os;
        match write::missing_in(
            pool,
            os::LEAD_NOTICE_PRIVILEGES,
            os::LEAD_NOTICE_SEQUENCE_PRIVILEGES,
        )
        .await
        {
            Ok(m) if m.is_empty() => notice = true,
            Ok(m) => eprintln!("front: objective loop lead notice off — missing privileges {m:?}"),
            Err(_) => eprintln!("front: objective loop lead notice off — privilege check failed"),
        }
    }
    eprintln!(
        "front: objective loop on ({}{}{})",
        if post.is_some() {
            "recalling"
        } else {
            "shadow"
        },
        if stall { ", stall stop" } else { "" },
        if notice { ", lead notice" } else { "" }
    );
    ol::enable(pool.clone(), post, stall, notice);
    // HD2′ — 턴 끝 처분 검사. 스위치가 `turn`·`on` 이고 처분 판정을 읽을 권한(계획 진행 + 처분)이 다 있을 때만.
    {
        use harkroom_server::loops::{plan_dispose as pd, plan_progress as pp};
        if pd::mode(std::env::var(pd::SWITCH_ENV).ok().as_deref()) >= pd::Mode::Turn {
            let need: Vec<(&str, &str)> = pp::PLAN_PROGRESS_PRIVILEGES
                .iter()
                .chain(pd::PLAN_DISPOSE_PRIVILEGES)
                .copied()
                .collect();
            match write::missing_in(pool, &need, &[]).await {
                Ok(m) if m.is_empty() => {
                    pd::enable_turn();
                    eprintln!("front: plan dispose turn-end check on");
                }
                Ok(m) => {
                    eprintln!("front: plan dispose turn-end check off — missing privileges {m:?}")
                }
                Err(e) => eprintln!(
                    "front: plan dispose turn-end check off — privilege check failed: {e}"
                ),
            }
        }
    }
}

/// 턴이 서지 않은 위임 감시 — 읽기 권한이 다 있을 때만 켠다. 턴 끝 판정이 켜진 뒤에 부른다. 알림은 목적 루프의 위임자 알림이
/// 켜져 있을 때만 나간다(`objective_loop::lead_notice_pool`). 기한 루프가 돈다.
async fn enable_no_turn_sweep(pool: &sqlx::PgPool) {
    use harkroom_server::core::delegation_recall as dr;
    let needed = [dr::RECALL_PRIVILEGES, dr::UNJUDGED_PRIVILEGES].concat();
    match write::missing_in(pool, &needed, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: no-turn delegation sweep on");
            dr::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: no-turn delegation sweep off — missing privileges {m:?}"),
        Err(_) => eprintln!("front: no-turn delegation sweep off — privilege check failed"),
    }
}

/// F1c-2a 뿌리 예산 그림자 — 스위치(`HARKROOM_ROOT_BUDGET`, 기본 off)가 켜져 있고 읽기 권한이 다 있을 때만. 기록만 한다
/// (`on` 도 지금은 그림자다 — 거절 갈래가 아직 없다). 수를 세는 턴 끝 판정 사건이 있어야 하므로 판정이 켜진 뒤에 부른다.
async fn enable_root_budget(pool: &sqlx::PgPool) {
    use harkroom_server::core::root_budget;
    if !root_budget::switch_from_env() {
        return;
    }
    match write::missing_in(pool, root_budget::ROOT_BUDGET_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: root budget on (shadow)");
            root_budget::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: root budget off — missing privileges {m:?}"),
        Err(_) => eprintln!("front: root budget off — privilege check failed"),
    }
}

/// AG3 — 고르기 새 규칙 그림자. 스위치(`HARKROOM_RUN_RESOLVE=shadow`, 기본 off)가 켜져 있고 줄 상태 읽기 권한이 다 있을 때만.
/// 견준 결과를 적기만 한다 — 자격 고르기의 답은 바뀌지 않는다.
async fn enable_run_resolve(pool: &sqlx::PgPool) {
    use harkroom_server::core::{exec_line_status, run_resolve};
    if !run_resolve::switch_from_env() {
        return;
    }
    match write::missing_in(pool, exec_line_status::LINE_STATUS_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: run resolve on (shadow)");
            run_resolve::enable();
        }
        Ok(m) => eprintln!("front: run resolve off — missing privileges {m:?}"),
        Err(_) => eprintln!("front: run resolve off — privilege check failed"),
    }
}

/// 한도 표지 적기(키 하루 상한 · 구독 한도 알림) — 단계 고르기가 `on` 일 때만 부른다. 권한이 없으면 표지만 안 적고 고르기는 그대로 돈다.
async fn enable_cred_limit(pool: &sqlx::PgPool) {
    use harkroom_server::core::cred_limit as cl;
    match write::missing_in(pool, cl::LIMIT_MARK_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: credential limit marks on");
            cl::enable_marks();
        }
        Ok(m) => {
            eprintln!("front: credential limit marks off — missing privileges {m:?}");
            return;
        }
        Err(_) => {
            eprintln!("front: credential limit marks off — privilege check failed");
            return;
        }
    }
    // 구독 한도 알림(`POST /agent/exec-combo/credential/limit`)은 임대에 적힌 자격 줄을 읽는다 — 그 권한이 없으면 알림만 적지 않는다.
    match write::missing_in(pool, cl::LIMIT_REPORT_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => cl::enable_limit_report(),
        Ok(m) => eprintln!("front: credential limit report off — missing privileges {m:?}"),
        Err(_) => eprintln!("front: credential limit report off — privilege check failed"),
    }
    // 한도에 닿은 때를 임대 줄에도 적는다(마이그레이션 323) — 없으면 다시 주기 판정이 표지의 시각을 본다(앞 판 그대로).
    match write::missing_in(pool, cl::LEASE_LIMIT_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => cl::enable_lease_limit(),
        Ok(m) => eprintln!("front: per-lease limit note off — missing privileges {m:?}"),
        Err(_) => eprintln!("front: per-lease limit note off — privilege check failed"),
    }
    // 로그인 없음 표지는 알린 에이전트에만 건다 — 누가 알렸나를 임대에서 못 읽으면 적지도 읽지도 않는다.
    match write::missing_in(pool, cl::LOGIN_MISSING_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => cl::enable_login_missing(),
        Ok(m) => eprintln!("front: login missing mark off — missing privileges {m:?}"),
        Err(_) => eprintln!("front: login missing mark off — privilege check failed"),
    }
}

/// X3a(D10) — 임대 발급 때 자격을 한 번 골라 임대에 적는다. 자격 고르기가 켜졌고 임대 자격 칸을 읽고 적을 권한이 있을 때만.
/// 단계 고르기 스위치와 따로다 — 꺼져 있으면 발급은 그대로고 턴 답이 예전처럼 고른다.
async fn enable_lease_pick(pool: &sqlx::PgPool) {
    use harkroom_server::core::lease_pick as lp;
    match write::missing_in(pool, lp::LEASE_PICK_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: lease credential pick on");
            lp::enable_lease_pick();
        }
        Ok(m) => eprintln!("front: lease credential pick off — missing privileges {m:?}"),
        Err(_) => eprintln!("front: lease credential pick off — privilege check failed"),
    }
}

/// X3 — 단계 거름·점수로 자격 고르기. 스위치(`HARKROOM_CRED_TIER`, 기본 off)가 켜져 있고 발급 때 고르기가 켜졌고 읽기 권한이
/// 다 있을 때만. `shadow` 는 고른 답을 적기만, `on` 은 임대 발급 때 이 고르기로 답한다.
async fn enable_cred_tier(pool: &sqlx::PgPool) {
    use harkroom_server::core::{cred_tier as ct, lease_pick as lp};
    let Some(mode) = ct::mode_from_env() else {
        return;
    };
    if !lp::lease_pick_enabled() {
        eprintln!("front: credential tier off — lease credential pick is off");
        return;
    }
    match write::missing_in(pool, ct::CRED_TIER_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!(
                "front: credential tier on ({})",
                if mode == ct::Mode::On { "on" } else { "shadow" }
            );
            ct::enable(mode);
            if mode == ct::Mode::On {
                enable_cred_limit(pool).await;
            }
            // N3 — 「바쁨」 규칙(임대 수 ≥ 풀의 계정 수면 기다림)을 걷었는지 한 줄(기동 때의 값이다 — 스위치 표로 뒤에 바뀔 수 있다).
            eprintln!(
                "front: credential busy rule {} ({})",
                if ct::no_busy() { "dropped" } else { "kept" },
                ct::NO_BUSY_ENV
            );
            match write::missing_in(pool, ct::KEY_RUN_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => ct::enable_key_run(),
                Ok(m) => eprintln!("front: key device run check off — missing privileges {m:?}"),
                Err(_) => eprintln!("front: key device run check off — privilege check failed"),
            }
            // X5b — 하네스 집합으로 고르기(`on` 일 때만 쓰인다). 권한이 없으면 첫 하네스 하나로 고른다(지금 그대로) — 기동은 막지 않는다.
            match write::missing_in(pool, ct::HARNESS_PICK_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => {
                    eprintln!("front: credential harness set pick on");
                    ct::enable_harness_pick();
                }
                Ok(m) => {
                    eprintln!("front: credential harness set pick off — missing privileges {m:?}")
                }
                Err(_) => {
                    eprintln!("front: credential harness set pick off — privilege check failed")
                }
            }
        }
        Ok(m) => eprintln!("front: credential tier off — missing privileges {m:?}"),
        Err(_) => eprintln!("front: credential tier off — privilege check failed"),
    }
}

/// LP0 목적 루프 그림자 측정 — 턴 끝 판정 뒤에 「루프였다면」 건수를 측정에 적는다(기록만). 읽기 권한이 모자라면 켜지 않는다.
async fn enable_loop_shadow(pool: &sqlx::PgPool) {
    use harkroom_server::core::loop_shadow;
    match write::missing_in(pool, loop_shadow::LOOP_SHADOW_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: loop shadow on");
            loop_shadow::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: loop shadow off — missing privileges {m:?}"),
        Err(_) => eprintln!("front: loop shadow off — privilege check failed"),
    }
}

/// I2c 턴 끝 판정 — 임대가 끝날 때 판정을 작업 사건으로 적는다. 언제나 켬(옛 스위치 `HARKROOM_TURN_END_JUDGE` 는 걷었다)이고, 권한이 모자라면 켜지 않는다
/// (기록만 빠지고 나머지는 그대로). 닫기 권한까지 있으면 판정대로 뿌리 작업을 닫고 옛 뿌리를 정리한다 —
/// 닫기 권한이 없으면 `shadow` 로 돈다. 켤 때 닫히지 않은 옛 뿌리 작업을 세어 한 줄 남긴다.
async fn enable_turn_end_judge(pool: &sqlx::PgPool) {
    use harkroom_server::core::turn_end_judge;
    let db = |e: &sqlx::Error| db_trace::kind(e);
    match write::missing_in(
        pool,
        turn_end_judge::TURN_JUDGE_PRIVILEGES,
        harkroom_server::core::work::WORK_SEQUENCE_PRIVILEGES,
    )
    .await
    {
        Ok(m) if m.is_empty() => {
            let mut mode = turn_end_judge::Mode::Shadow;
            match write::missing_in(pool, turn_end_judge::TURN_CLOSE_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => mode = turn_end_judge::Mode::On,
                Ok(m) => {
                    eprintln!("front: turn end judge stays shadow — missing close privileges {m:?}")
                }
                Err(e) => eprintln!(
                    "front: turn end judge stays shadow — privilege check failed ({})",
                    db(&e)
                ),
            }
            let on = mode == turn_end_judge::Mode::On;
            eprintln!(
                "front: turn end judge on ({})",
                if on { "closing" } else { "shadow" }
            );
            turn_end_judge::enable(pool.clone(), mode);
            enable_no_turn_sweep(pool).await;
            enable_others_spoke(pool).await;
            enable_loop_shadow(pool).await;
            enable_root_budget(pool).await;
            enable_objective_loop(pool).await;
            // FX2b 늦은 판정 — 스위치(`HARKROOM_LATE_JUDGE`, 기본 off). 읽는 것은 판정 권한 안이다. 위임 기한 루프가 돈다.
            let late = turn_end_judge::late_from_env();
            if late != turn_end_judge::Late::Off {
                eprintln!(
                    "front: late judge on ({})",
                    if late == turn_end_judge::Late::On {
                        "judging"
                    } else {
                        "shadow"
                    }
                );
                turn_end_judge::enable_late(late);
            }
            match turn_end_judge::open_roots(pool).await {
                Ok((all, old, idle)) => eprintln!(
                    "front: turn end judge — open root works {all} (older than a day {old}, idle {idle})"
                ),
                Err(e) => eprintln!(
                    "front: turn end judge — open root count failed ({})",
                    db(&e)
                ),
            }
            if on {
                turn_end_judge::spawn_sweep(pool.clone());
                match write::missing_in(pool, turn_end_judge::STOPPED_PRIVILEGES, &[]).await {
                    Ok(m) if m.is_empty() => turn_end_judge::enable_stopped(),
                    Ok(m) => {
                        eprintln!("front: stopped turn sweep off — missing privileges {m:?}")
                    }
                    Err(e) => eprintln!(
                        "front: stopped turn sweep off — privilege check failed ({})",
                        db(&e)
                    ),
                }
            }
        }
        Ok(m) => eprintln!("front: turn end judge off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: turn end judge off — privilege check failed ({})",
            db(&e)
        ),
    }
}

/// 도는 턴에 다른 사람의 글이 섰는지의 기록(`turn.others_spoke`) — 턴 끝 판정이 켜져 있을 때만 돈다. 권한이 모자라면 적지 않는다.
async fn enable_others_spoke(pool: &sqlx::PgPool) {
    use harkroom_server::core::others_spoke;
    match write::missing_in(pool, others_spoke::PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: others spoke record on");
            others_spoke::enable();
        }
        Ok(m) => eprintln!("front: others spoke record off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: others spoke record off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// H1 에이전트×기기 허용 표(`agent_operator_allow`). 권한이 모자라면 켜지 않는다 — 이 기능만 빠지고 오퍼레이터 코어·배정은 그대로 돈다.
/// 켤 때 한 번 배정에 맞춘다(꺼져 있던 동안·놓친 맞추기를 메운다).
async fn enable_device_allow(pool: &sqlx::PgPool) {
    use harkroom_server::core::device_allow;
    match write::missing_in(pool, device_allow::DEVICE_ALLOW_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: device allow on");
            device_allow::enable(pool.clone());
            if device_allow::switch_from_env() {
                match write::missing_in(pool, device_allow::DEVICE_ALLOW_MANAGE_PRIVILEGES, &[])
                    .await
                {
                    Ok(m) if m.is_empty() => {
                        eprintln!("front: device allow manage on (shadow)");
                        device_allow::enable_manage();
                        match write::missing_in(
                            pool,
                            device_allow::DEVICE_ALLOW_SUSPEND_PRIVILEGES,
                            &[],
                        )
                        .await
                        {
                            Ok(m) if m.is_empty() => device_allow::enable_suspend(),
                            Ok(m) => eprintln!(
                                "front: device allow remove keeps bound secret grants — missing privileges {m:?}"
                            ),
                            Err(_) => eprintln!(
                                "front: device allow remove keeps bound secret grants — privilege check failed"
                            ),
                        }
                    }
                    Ok(m) => {
                        eprintln!("front: device allow manage off — missing privileges {m:?}")
                    }
                    Err(_) => eprintln!("front: device allow manage off — privilege check failed"),
                }
            }
            device_allow::sync(None);
        }
        Ok(m) => eprintln!("front: device allow off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: device allow off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// MO2a 문지기 그림자·MO2b 켬(`core/gate_shadow.rs`) — `HARKROOM_MULTI_DEVICE` 가 켜져 있고 읽기 권한이 다 있을 때만. `shadow` 면 재기만,
/// `on` 이면 인증·중계·정의 재전송·깨움이 「배정 ∪ 허용 표」로 판정한다.
async fn enable_gate_shadow(pool: &sqlx::PgPool) {
    use harkroom_server::core::{device_allow, gate_shadow};
    if !device_allow::switch_from_env() {
        return;
    }
    match write::missing_in(pool, gate_shadow::GATE_SHADOW_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            // MO2b — `on` 이면 네 문지기가 허용 표로 판정한다. 허용 표 관리가 꺼졌거나 부여 세기 권한이 모자라면 켜지 않고
            // 그림자로 내린다(크게 적는다 — 좁히는 쪽).
            let want_on = gate_shadow::on_from_env();
            let gate_on = want_on
                && device_allow::manage_on()
                && match write::missing_in(pool, gate_shadow::GATE_ON_PRIVILEGES, &[]).await {
                    Ok(m) if m.is_empty() => true,
                    Ok(m) => {
                        eprintln!(
                            "front: !!! device gate ON refused — missing privileges {m:?}; staying shadow"
                        );
                        false
                    }
                    Err(e) => {
                        eprintln!(
                            "front: !!! device gate ON refused — privilege check failed ({}); staying shadow",
                            db_trace::kind(&e)
                        );
                        false
                    }
                };
            if want_on && !gate_on && !device_allow::manage_on() {
                eprintln!(
                    "front: !!! device gate ON refused — device allow manage is off; staying shadow"
                );
            }
            if gate_on {
                // security n2 — 켜는 순간 새로 살아나는 기기 지정 부여(그 기기가 배정이 아님)를 센다.
                match sqlx::query_scalar::<_, i64>(gate_shadow::BOUND_OFF_ASSIGNMENT_SQL)
                    .fetch_one(pool)
                    .await
                {
                    Ok(n) => eprintln!(
                        "front: !!! device gate ON — {n} device-bound secret grant(s) on non-assigned devices are now reachable"
                    ),
                    Err(_) => eprintln!("front: !!! device gate ON — bound grant count failed"),
                }
            } else {
                eprintln!("front: gate shadow on");
            }
            gate_shadow::enable(pool.clone(), gate_on);
        }
        Ok(m) => eprintln!("front: gate shadow off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: gate shadow off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// 도는 기기를 「쓰는 차례」의 줄에서 정하기(`core/run_device.rs`) — `HARKROOM_RUN_DEVICE=on` 이고 앞 스위치들이 실제로 켜졌을 때만.
/// 하나라도 아니면 켜지 않고 크게 적는다(지금 판정 그대로).
async fn enable_run_device(pool: &sqlx::PgPool) {
    use harkroom_server::core::{
        cred_tier, gate_shadow, run_device, run_device_shadow, secret_device,
    };
    if !run_device::switch_from_env() {
        return;
    }
    let need = run_device_shadow::RUN_SHADOW_PRIVILEGES;
    let privileges_ok = match write::missing_in(pool, need, &[]).await {
        Ok(m) if m.is_empty() => true,
        Ok(m) => {
            eprintln!("front: !!! run device — missing privileges {m:?}");
            false
        }
        Err(e) => {
            eprintln!(
                "front: !!! run device — privilege check failed ({})",
                db_trace::kind(&e)
            );
            false
        }
    };
    match run_device::refusal(
        gate_shadow::gate_on(),
        secret_device::mode(),
        cred_tier::mode(),
        privileges_ok,
    ) {
        Some(why) => {
            eprintln!("front: !!! run device ON refused — {why}; devices stay as assigned")
        }
        None => {
            run_device::enable(pool.clone());
            eprintln!("front: run device on (devices come from the credential lines)");
        }
    }
}

/// 새로 돌 수 있게 된 기기의 책임자 알림(`core/run_device_notice.rs`) — 도는 기기를 줄에서 정하는 것이 실제로 켜졌을 때만.
async fn enable_run_device_notice(post: harkroom_server::core::msg_post::PostState) {
    use harkroom_server::core::{decide_owner_notice, run_device, run_device_notice as rn};
    if !run_device::on() {
        return;
    }
    for need in [
        decide_owner_notice::OWNER_NOTICE_PRIVILEGES,
        rn::NOTICE_PRIVILEGES,
    ] {
        match write::missing_in(&post.write, need, &[]).await {
            Ok(m) if m.is_empty() => {}
            Ok(m) => {
                eprintln!("front: !!! run device notice off — missing privileges {m:?}");
                return;
            }
            Err(e) => {
                eprintln!(
                    "front: !!! run device notice off — privilege check failed ({})",
                    db_trace::kind(&e)
                );
                return;
            }
        }
    }
    match rn::enable(post).await {
        Ok(()) => eprintln!("front: run device notice on"),
        Err(e) => eprintln!(
            "front: !!! run device notice off — first record failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// MO4 비밀 꺼내기 기기 판정(`core/secret_device.rs`). 허용 표 기능(`enable_device_allow`) 뒤에 부른다 — 그것이 꺼져 있으면 `on` 을
/// 받지 않고 `shadow` 로 내리고, 읽기 권한이 모자라면 끈다. 어느 쪽이든 크게 적는다(조용히 모든 꺼내기를 막지 않는다).
async fn enable_secret_device(pool: &sqlx::PgPool) {
    use harkroom_server::core::{device_allow, secret_device};
    let want = secret_device::switch_from_env();
    if want == secret_device::Mode::Off {
        return;
    }
    let privileges_ok = match write::missing_in(pool, secret_device::SECRET_DEVICE_PRIVILEGES, &[])
        .await
    {
        Ok(m) if m.is_empty() => true,
        Ok(m) => {
            eprintln!(
                "front: !!! secret device check OFF — missing privileges {m:?} (asked {want:?})"
            );
            false
        }
        Err(e) => {
            eprintln!(
                "front: !!! secret device check OFF — privilege check failed ({}) (asked {want:?})",
                db_trace::kind(&e)
            );
            false
        }
    };
    let mode = secret_device::settle(want, device_allow::pool().is_some(), privileges_ok);
    if mode != want && privileges_ok {
        eprintln!(
            "front: !!! secret device check lowered to {mode:?} — device allow table is off (asked {want:?})"
        );
    }
    if mode != secret_device::Mode::Off {
        eprintln!("front: secret device check {mode:?}");
    }
    secret_device::enable(mode);
}

/// 스레드 집 규칙·오퍼레이터 최소 판 그림자(`core/thread_home.rs`). 스위치가 둘 다 꺼져 있거나 권한이 모자라면 켜지 않는다 — 스레드 임대는 그대로 돈다.
async fn enable_thread_home(pool: &sqlx::PgPool) {
    use harkroom_server::core::thread_home;
    let (home, min) = (
        thread_home::switch_from_env(),
        thread_home::min_version_from_env(),
    );
    if !home && min.is_none() {
        if thread_home::gate_from_env() != thread_home::Gate::Off {
            eprintln!(
                "front: !!! min operator version gate OFF — {} is unset or unreadable",
                thread_home::MIN_VERSION_ENV
            );
        }
        return;
    }
    match write::missing_in(pool, thread_home::THREAD_HOME_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!(
                "front: thread home shadow {} · min operator version shadow {} · gate {}",
                if home { "on" } else { "off" },
                if min.is_some() { "on" } else { "off" },
                if min.is_some() {
                    thread_home::gate_from_env().label()
                } else {
                    "off"
                }
            );
            thread_home::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: thread home shadow off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: thread home shadow off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// G1 원장 위임장 기록과 실제 판정 갈래 — 언제나 켬(옛 스위치 `HARKROOM_LEDGER_MANDATE` 는 걷었다). 권한이 모자라면 켜지 않는다 — 머지 판정은 그대로 돈다.
async fn enable_ledger_mandate(pool: &sqlx::PgPool) {
    use harkroom_server::core::{ledger_mandate, mandate_line_match};
    let mut need = ledger_mandate::LEDGER_MANDATE_PRIVILEGES.to_vec();
    need.extend_from_slice(mandate_line_match::MERGE_CHECKS_MANDATE_PRIVILEGES);
    match write::missing_in(pool, &need, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: ledger mandate shadow on");
            ledger_mandate::enable(pool.clone());
            eprintln!("front: ledger mandate judge on");
            ledger_mandate::enable_judge();
        }
        Ok(m) => eprintln!("front: ledger mandate shadow off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: ledger mandate shadow off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// 일이 비었거나 담당이 다른 턴 임대의 까닭 기록 — 읽기만 하고 임대·판정은 그대로다. 권한이 모자라면 기록하지 않는다.
async fn enable_lease_work_gap(pool: &sqlx::PgPool) {
    use harkroom_server::core::{auth_work_shadow, lease_work_gap, wake_origin};
    let mut need = auth_work_shadow::SHADOW_PRIVILEGES.to_vec();
    need.extend_from_slice(wake_origin::AUTH_WORK_PRIVILEGES);
    match write::missing_in(pool, &need, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: lease work gap measure on");
            lease_work_gap::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: lease work gap measure off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: lease work gap measure off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// 일에 묶은 위임장으로 본 머지 판정의 기록 — 읽기만 하고 판정은 그대로다. 권한이 모자라면 기록하지 않는다.
async fn enable_auth_work_shadow(pool: &sqlx::PgPool) {
    use harkroom_server::core::{auth_work_shadow, mandate_line_match, wake_origin};
    let mut need = auth_work_shadow::SHADOW_PRIVILEGES.to_vec();
    need.extend_from_slice(mandate_line_match::MERGE_CHECKS_MANDATE_PRIVILEGES);
    need.extend_from_slice(wake_origin::AUTH_WORK_PRIVILEGES);
    match write::missing_in(pool, &need, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: auth work merge shadow on");
            auth_work_shadow::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: auth work merge shadow off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: auth work merge shadow off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// 머지를 「시킨 일」로 본 판정의 기록 — 읽기만 하고 판정은 그대로다. 권한이 모자라면 기록하지 않는다.
async fn enable_merge_asked_shadow(pool: &sqlx::PgPool) {
    use harkroom_server::core::{
        auth_work_shadow, mandate_line_match, merge_asked_shadow, wake_origin,
    };
    let need: Vec<(&str, &str)> = [
        auth_work_shadow::SHADOW_PRIVILEGES,
        mandate_line_match::MERGE_CHECKS_MANDATE_PRIVILEGES,
        wake_origin::AUTH_WORK_PRIVILEGES,
        merge_asked_shadow::ASKED_PRIVILEGES,
    ]
    .concat();
    match write::missing_in(pool, &need, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: merge asked shadow on");
            merge_asked_shadow::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: merge asked shadow off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: merge asked shadow off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// 시킨 일의 머지를 줄 없이도 본다(`core/merge_asked_judge.rs`) — 적힌 소유자에게만. 권한이 모자라면 켜지 않는다(지금처럼 카드).
async fn enable_merge_asked(pool: &sqlx::PgPool) {
    use harkroom_server::core::{merge_asked_judge, merge_work_judge};
    use harkroom_server::env_once;
    let Some(raw) = env_once::get(&env_once::MERGE_ASKED_OWNERS) else {
        return;
    };
    let owners = merge_asked_judge::parse_owners(Some(raw));
    if owners.is_empty() || !merge_work_judge::on() {
        eprintln!("front: merge by asked work off — no valid owner list");
        return;
    }
    match write::missing_in(pool, merge_asked_judge::ASKED_JUDGE_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: merge by asked work on ({} owners)", owners.len());
            merge_asked_judge::enable(owners);
        }
        Ok(m) => eprintln!("front: merge by asked work off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: merge by asked work off — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
}

/// 머지 판정이 일의 뿌리 위임장을 본다. 권한이 모자라도 켠다 — 읽지 못한 판정은 닫히고(1회 승인은 남는다), 예전 판정으로 돌아가지 않는다.
/// `HARKROOM_REQUIRE_GRANTS=1` 이면 모자란 채로 뜨지 않는다.
async fn enable_merge_work(pool: &sqlx::PgPool) {
    use harkroom_server::core::{
        auth_work_shadow, mandate_line_match, merge_work_judge, wake_origin,
    };
    let need: Vec<(&str, &str)> = [
        auth_work_shadow::SHADOW_PRIVILEGES,
        mandate_line_match::MERGE_CHECKS_MANDATE_PRIVILEGES,
        mandate_line_match::MERGE_CHECKS_ENFORCE_PRIVILEGES,
        wake_origin::AUTH_WORK_PRIVILEGES,
        merge_work_judge::JUDGE_PRIVILEGES,
    ]
    .concat();
    match write::missing_in(pool, &need, &[]).await {
        Ok(m) if m.is_empty() => eprintln!("front: merge judged by work on"),
        Ok(m) => {
            eprintln!("front: merge judged by work closed — missing privileges {m:?}");
            refuse_missing_grants(&m);
        }
        Err(e) => eprintln!(
            "front: merge judged by work on — privilege check failed ({})",
            db_trace::kind(&e)
        ),
    }
    merge_work_judge::enable(pool.clone());
}

/// 턴에 싣는 도구 허락을 일로 찾는다(`core/tool_work_judge.rs`). 머지([`enable_merge_work`])처럼 권한이 모자라도 켠다 — 읽지 못한 판정은 줄 0개이고
/// 예전 판정으로 돌아가지 않는다. 판정은 쓰기 풀이, 시킨 사람은 두 풀이 읽으므로 `HARKROOM_GRANT_PRINCIPAL` 과 상관없이 둘 다 본다.
/// `HARKROOM_REQUIRE_GRANTS=1` 이면 모자란 채로 뜨지 않는다.
async fn enable_tool_work(read: &sqlx::PgPool, write: &sqlx::PgPool) {
    use harkroom_server::core::{grant_key, tool_work_judge};
    let mut asker = grant_key::asker_privileges();
    asker.extend(
        grant_key::GRANT_KEY_PRIVILEGES
            .iter()
            .filter(|(c, p)| c.starts_with("secret_turn_lease.") && *p == "SELECT"),
    );
    let mut judge = tool_work_judge::privileges();
    judge.extend_from_slice(&asker);
    for (name, pool, need) in [("write", write, &judge), ("read", read, &asker)] {
        match write::missing_in(pool, need, &[]).await {
            Ok(m) if m.is_empty() => eprintln!("front: tools judged by work on ({name} pool)"),
            Ok(m) => {
                eprintln!(
                    "front: tools judged by work closed — {name} pool missing privileges {m:?}"
                );
                refuse_missing_grants(&m);
            }
            Err(e) => eprintln!(
                "front: tools judged by work on — {name} pool privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    tool_work_judge::enable(write.clone());
}

/// E3-5 깨움 행이 유일한 원천이다 — 옛 스위치 넷(`HARKROOM_WAKE_WRITE`·`_SOURCE`·`_CAUSE`·`_ONLY`)과 inbox 되돌아가기 길은 없다.
/// 두 풀에 깨움 행 권한이 모자라면 기동하지 않는다(깨움을 잃은 채 도는 것보다 낫다 — 되돌아갈 inbox 길이 없다).
async fn require_wake(read: &sqlx::PgPool, write: Option<&sqlx::PgPool>) {
    use harkroom_server::core::{wake_cause, wake_only, wake_source, wake_write};
    let Some(write) = write else {
        eprintln!("front: refusing to start — wake rows need the write pool");
        std::process::exit(1);
    };
    let read_want: Vec<(&str, &str)> = wake_source::WAKE_SOURCE_PRIVILEGES
        .iter()
        .chain(wake_source::WAKE_READER_PRIVILEGES)
        .chain(wake_cause::WAKE_CAUSE_PRIVILEGES)
        .chain(wake_only::WAKE_ONLY_READ_PRIVILEGES)
        .copied()
        .collect();
    let write_want: Vec<(&str, &str)> = read_want
        .iter()
        .chain(wake_write::WAKE_WRITE_PRIVILEGES)
        .chain(wake_only::WAKE_ONLY_WRITE_PRIVILEGES)
        .chain(wake_only::WAKE_ONLY_ON_PRIVILEGES)
        .copied()
        .collect();
    for (name, pool, want) in [("read", read, &read_want), ("write", write, &write_want)] {
        match write::missing_in(pool, want, &[]).await {
            Ok(m) if m.is_empty() => {}
            Ok(m) => {
                eprintln!("front: refusing to start — {name} pool missing wake privileges {m:?}");
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!(
                    "front: refusing to start — wake privilege check failed ({})",
                    db_trace::kind(&e)
                );
                std::process::exit(1);
            }
        }
    }
}

/// PX5 조각 판정 — MCP `piece.verdict` 가 판정 한 줄을 쓸 풀. 스위치(`HARKROOM_PIECE_VERDICT`)가 켜져 있을 때만
/// 권한을 대조하고, 모자라면 켜지 않는다(그 도구는 `piece_verdict_disabled` 로 답한다). 꺼져 있으면 권한도 보지 않는다.
async fn enable_piece_verdict(pool: &sqlx::PgPool) {
    use harkroom_server::core::piece_verdict as pv;
    if !pv::switch_from_env() {
        return;
    }
    match write::missing_in(pool, pv::PIECE_VERDICT_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: piece verdict on");
            pv::enable(pool.clone());
        }
        Ok(m) => {
            eprintln!("front: piece verdict off — missing privileges {m:?}");
            refuse_missing_grants(&m);
        }
        Err(_) => eprintln!("front: piece verdict off — privilege check failed"),
    }
}

/// LP1 끝 선언 — `objective.set` 이 작업 사건 한 줄을 쓸 풀. 권한이 모자라면 켜지 않는다(그 도구만 `objective_unavailable` 로 답한다).
async fn enable_objective(pool: &sqlx::PgPool) {
    use harkroom_server::core::mcp::objective;
    let seq = harkroom_server::core::work::WORK_SEQUENCE_PRIVILEGES;
    match write::missing_in(pool, objective::OBJECTIVE_PRIVILEGES, seq).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: objective declare on");
            objective::enable(pool.clone());
        }
        Ok(m) => eprintln!("front: objective declare off — missing privileges {m:?}"),
        Err(_) => eprintln!("front: objective declare off — privilege check failed"),
    }
}

/// B2 글 → 작업 라우팅(언제나 켬 — 옛 스위치 `HARKROOM_WORK_ROUTE` 는 걷었다). 권한이 모자라면 켜지 않는다 — 기록만 빠지고
/// 글 올리기는 그대로 돈다. `work` 고치기 권한이 있으면 글이 간 열린 작업의 시각도 고친다. 없으면 `shadow` 로 돈다.
async fn enable_work_route(pool: &sqlx::PgPool) {
    use harkroom_server::core::{work, work_route};
    let db = |e: &sqlx::Error| db_trace::kind(e);
    let seq = work::WORK_SEQUENCE_PRIVILEGES;
    match write::missing_in(pool, work_route::WORK_ROUTE_PRIVILEGES, seq).await {
        Ok(m) if m.is_empty() => {
            let mut on = false;
            match write::missing_in(pool, work_route::WORK_ROUTE_ON_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => on = true,
                Ok(m) => eprintln!("front: work route stays shadow — missing privileges {m:?}"),
                Err(e) => eprintln!(
                    "front: work route stays shadow — privilege check failed ({})",
                    db(&e)
                ),
            }
            // P2a 쪼개기 — `HARKROOM_WORK_ROUTE_SPLIT`(기본 off). 꺼져 있으면 예전과 같다.
            let split = work_route::split_from_env();
            eprintln!(
                "front: work route on ({}, split {})",
                if on { "on" } else { "shadow" },
                split.as_str()
            );
            work_route::set_split(split);
            work_route::enable(pool.clone(), on);
        }
        Ok(m) => eprintln!("front: work route off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: work route off — privilege check failed ({})",
            db(&e)
        ),
    }
}

/// 임베딩 서비스(기억 벡터 검색)의 준비 상태를 지켜본다. 설정이 없거나 틀리면 낱말 검색만 쓴다 — 기동은 막지 않는다.
fn spawn_embed() -> Option<std::sync::Arc<harkroom_server::embed::Embedder>> {
    use harkroom_server::embed::{EmbedConfig, Embedder, spawn_health};
    match EmbedConfig::from_env(|k| std::env::var(k).ok()) {
        Ok(None) => {
            eprintln!("front: embed off — HARKROOM_EMBED_URL unset");
            None
        }
        Ok(Some(cfg)) => {
            eprintln!("front: embed on (model={} dim={})", cfg.model, cfg.dim);
            let embedder = std::sync::Arc::new(Embedder::new(cfg));
            spawn_health(embedder.clone());
            Some(embedder)
        }
        Err(e) => {
            eprintln!("front: embed off — {e}");
            None
        }
    }
}

/// 기억 하이브리드 검색 — 스위치가 켜져 있고, 임베딩·조각 표·읽기 권한이 다 있을 때만. 하나라도 없으면 낱말 검색만(기동은 막지 않는다).
async fn enable_memory_hybrid(
    pool: &sqlx::PgPool,
    embedder: Option<&std::sync::Arc<harkroom_server::embed::Embedder>>,
) {
    use harkroom_server::core::mem_hybrid as mh;
    let db = |e: &sqlx::Error| db_trace::kind(e);
    if !mh::switch_on(std::env::var(mh::SWITCH_ENV).ok().as_deref()) {
        eprintln!("front: memory hybrid off ({} not on)", mh::SWITCH_ENV);
        return;
    }
    let Some(embedder) = embedder else {
        eprintln!("front: memory hybrid off — embed off");
        return;
    };
    let min_sim = match mh::min_sim(std::env::var(mh::MIN_SIM_ENV).ok().as_deref()) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("front: memory hybrid off — {e}");
            return;
        }
    };
    let search_min_sim =
        match mh::search_min_sim(std::env::var(mh::SEARCH_MIN_SIM_ENV).ok().as_deref()) {
            Ok(v) => v,
            Err(e) => {
                eprintln!("front: memory hybrid off — {e}");
                return;
            }
        };
    match harkroom_server::loops::memory_embed::table_exists(pool).await {
        Ok(true) => {}
        Ok(false) => {
            eprintln!("front: memory hybrid off — no agent_memory_chunk (pgvector)");
            return;
        }
        Err(e) => {
            eprintln!("front: memory hybrid off — table check failed ({})", db(&e));
            return;
        }
    }
    match write::missing_in(pool, mh::HYBRID_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!(
                "front: memory hybrid on (min similarity {min_sim}, search {search_min_sim})"
            );
            mh::enable(mh::Hybrid {
                embedder: embedder.clone(),
                min_sim,
                search_min_sim,
            });
        }
        Ok(m) => eprintln!("front: memory hybrid off — missing privileges {m:?}"),
        Err(e) => eprintln!(
            "front: memory hybrid off — privilege check failed ({})",
            db(&e)
        ),
    }
}

/// 단계 처분 판정(HD0′ 그림자) 상태 — 스위치가 꺼졌거나 읽기 권한이 없으면 `None`(그 훑기만 빠진다). 뿌리 작업을 읽을 권한이
/// 없으면 그 칸만 빠진다.
async fn plan_dispose_state(
    pool: &sqlx::PgPool,
    shadow: bool,
) -> Option<harkroom_server::loops::plan_dispose::DisposeState> {
    use harkroom_server::loops::plan_dispose as pd;
    if !shadow {
        return None;
    }
    match write::missing_in(pool, pd::PLAN_DISPOSE_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {}
        Ok(m) => {
            eprintln!("front: loop plan.progress dispose off — missing privileges {m:?}");
            return None;
        }
        Err(e) => {
            eprintln!("front: loop plan.progress dispose off — privilege check failed: {e}");
            return None;
        }
    }
    let roots = matches!(
        write::missing_in(pool, pd::PLAN_DISPOSE_ROOT_PRIVILEGES, &[]).await,
        Ok(m) if m.is_empty()
    );
    if !roots {
        eprintln!(
            "front: loop plan.progress dispose — root work columns unreadable, recorded as null"
        );
    }
    // HD3′ — 스위치 `on` 이면 훑기 깨움도 한다(실제로 부르는 것은 목적 루프가 `on` 이고 턴 끝 검사가 켜졌을 때만).
    // 깨움은 관리자를 적은 계정의 호출 판정(`WAKE_GATE_PRIVILEGES`)을 읽을 수 있을 때만.
    let waking = pd::mode(std::env::var(pd::SWITCH_ENV).ok().as_deref()) == pd::Mode::On
        && match write::missing_in(pool, pd::WAKE_GATE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!("front: loop plan.progress dispose wake off — missing privileges {m:?}");
                false
            }
            Err(e) => {
                eprintln!(
                    "front: loop plan.progress dispose wake off — privilege check failed: {e}"
                );
                false
            }
        };
    // 스냅숏(화면의 「손볼 곳」) — 스위치 `turn` 부터, `dispose` 칸을 읽고 쓸 수 있을 때만. 그림자(`shadow`)는 아무 행도 쓰지 않는다.
    let snap = pd::mode(std::env::var(pd::SWITCH_ENV).ok().as_deref()) >= pd::Mode::Turn
        && match write::missing_in(pool, pd::PLAN_DISPOSE_SNAPSHOT_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => true,
            Ok(m) => {
                eprintln!(
                    "front: loop plan.progress dispose snapshot off — missing privileges {m:?}"
                );
                false
            }
            Err(e) => {
                eprintln!(
                    "front: loop plan.progress dispose snapshot off — privilege check failed: {e}"
                );
                false
            }
        };
    if snap {
        pd::enable_snapshot();
    }
    Some(
        if waking {
            pd::DisposeState::waking(roots)
        } else {
            pd::DisposeState::new(roots)
        }
        .with_snapshot(snap),
    )
}

/// `HARKROOM_MESSAGE_SEARCH_TOOL` 이 있으면 그 도구만 돌리고 끝난다(성공 0 · 실패 1 · SIGTERM 143). 멈춰도 이어서 할 수 있다.
async fn run_message_search_tool() {
    use harkroom_server::loops::message_search as ms;
    let tool = match ms::tool(std::env::var(ms::TOOL_ENV).ok().as_deref()) {
        Ok(None) => return,
        Ok(Some(t)) => t,
        Err(e) => {
            eprintln!("front: refusing to start — {e}");
            std::process::exit(1);
        }
    };
    let name = tool.url_env();
    let Some(url) = std::env::var(name).ok().filter(|u| !u.is_empty()) else {
        eprintln!("message search tool: {name} is required");
        std::process::exit(1);
    };
    let code = tokio::select! {
        r = ms::run_tool(tool, &url, |n| std::env::var(n).ok()) => match r {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("{e}");
                1
            }
        },
        _ = shutdown() => 143,
    };
    std::process::exit(code);
}

/// 검색이 새 표를 읽게 한다 — 스위치(없으면 DB 의 기본값)가 새 표를 가리키고 준비가 됐을 때만. 아니면 옛 검색에 남는다(기동은 막지
/// 않는다). 검색 표의 뒤쪽 작업을 띄울지를 돌려준다.
async fn enable_search_table(pool: &sqlx::PgPool) -> bool {
    use harkroom_server::core::search_table as st;
    use harkroom_server::loops::message_search as ms;
    let by_default = st::table_by_default(pool).await;
    let worker = ms::worker_enabled(std::env::var(ms::WORKER_ENV).ok().as_deref(), by_default);
    let switch = std::env::var(st::READ_ENV).ok();
    st::enable(pool, switch.as_deref(), worker, by_default).await;
    worker
}

/// 검색 표의 뒤쪽 작업 — `on` 일 때만([`enable_search_table`]). 긴 색인이 다른 루프의 연결을 쥐지 않게 연결 하나짜리 풀을 따로 연다.
async fn spawn_message_search(url: &str, on: bool) {
    use harkroom_server::loops::message_search as ms;
    if !on {
        eprintln!("front: loop message.search off");
        return;
    }
    match open_message_search(url).await {
        Ok(pool) => {
            eprintln!("front: loop message.search on");
            ms::spawn(pool);
        }
        Err(why) => {
            let source = harkroom_server::core::search_table::source();
            eprintln!("{}", ms::off_line(source, &why));
        }
    }
}

/// 검색 표의 뒤쪽 작업이 쓸 풀 — 연결과 권한을 확인한다. 안 되면 까닭을 돌려준다.
async fn open_message_search(url: &str) -> Result<sqlx::PgPool, String> {
    use harkroom_server::loops::message_search as ms;
    let pool = async {
        db_trace::with_work(loop_pool_options(1), "hk-search")
            .connect_with(db_trace::options(url, "hk-search")?)
            .await
    }
    .await
    .map_err(|e| format!("connect failed ({})", db_trace::kind(&e)))?;
    match write::missing_in(&pool, ms::PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => Ok(pool),
        Ok(m) => Err(format!("missing privileges {m:?}")),
        Err(e) => Err(format!("privilege check failed ({})", db_trace::kind(&e))),
    }
}

/// 서버 루프 전용 풀(문지기·sweep)을 따로 연다 — 루프 tick 은 문지기 연결 1 + sweep 연결 1 + 이벤트 연결 1 을 쓰는데 쓰기 풀은
/// 요청과 나눠 쓴다. 이 풀이 막혀도 요청은 막히지 않는다. 권한([`loops::wake::WAKE_PRIVILEGES`])이 모자라면 띄우지 않는다(TS 에 남는다).
async fn spawn_loops(
    embedder: Option<std::sync::Arc<harkroom_server::embed::Embedder>>,
    search_worker: bool,
) {
    use harkroom_server::loops::{
        bg, bg_produce, delegation_deadline, delegation_stuck, mandate_idle, memory_embed,
        outbox_prune, permission_expire, plan_dispose, plan_progress, retention, scheduled, wake,
    };
    let Some(url) = std::env::var("DATABASE_WRITE_URL")
        .ok()
        .filter(|u| !u.is_empty())
    else {
        return;
    };
    spawn_message_search(&url, search_worker).await;
    // 풀 둘 — 문지기(잠금) 연결 전용 `gate` 와 sweep 이 쓰는 `pool`. 잠금 연결을 쥔 채 같은 풀에서 sweep 연결을 빌리면 루프가 겹칠 때
    // 풀이 바닥나 sweep 이 acquire 시한에 걸린다. gate 는 루프 수만큼(한 루프는 tick 하나에 잠금 연결 하나), pool 은 sweep 몫(wake 는
    // 한 건 트랜잭션 + 커밋 뒤 이벤트 = 2).
    let open = async |max: u32, name: &'static str| {
        db_trace::with_work(loop_pool_options(max), name)
            .connect_with(db_trace::options(&url, name)?)
            .await
    };
    let (gate, pool) = match (
        open(LOOP_GATE_CONNECTIONS, "hk-gate").await,
        open(LOOP_SWEEP_CONNECTIONS, "hk-sweep").await,
    ) {
        (Ok(g), Ok(p)) => (g, p),
        _ => {
            eprintln!("front: loops off — connect failed");
            return;
        }
    };
    match write::missing_in(&pool, wake::WAKE_PRIVILEGES, wake::WAKE_SEQUENCE_PRIVILEGES).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: loop wake on");
            wake::spawn(gate.clone(), pool.clone());
        }
        Ok(m) => eprintln!("front: loop wake off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop wake off — privilege check failed: {e}"),
    }
    // HD0′ — 단계 처분 판정(그림자·스냅숏·훑기 깨움). 스위치가 꺼져 있으면(기본) 권한도 보지 않고 띄우지 않는다.
    let dispose_shadow =
        plan_dispose::shadow_enabled(std::env::var(plan_dispose::SWITCH_ENV).ok().as_deref());
    if dispose_shadow {
        match write::missing_in(&pool, plan_progress::PLAN_PROGRESS_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => match plan_dispose_state(&pool, dispose_shadow).await {
                Some(dispose) => {
                    eprintln!(
                        "front: loop plan.progress on (dispose shadow true; snapshot {})",
                        dispose.snap
                    );
                    plan_progress::spawn(gate.clone(), pool.clone(), dispose);
                }
                None => eprintln!("front: loop plan.progress off — dispose unavailable"),
            },
            Ok(m) => eprintln!("front: loop plan.progress off — missing privileges {m:?}"),
            Err(e) => eprintln!("front: loop plan.progress off — privilege check failed: {e}"),
        }
    }
    // V3 — 기억 조각 채우기. 임베딩 설정이 있고 조각 표(pgvector)가 있을 때만.
    if let Some(embedder) = embedder {
        match memory_embed::table_exists(&pool).await {
            Ok(false) => {
                eprintln!("front: loop memory.embed off — no agent_memory_chunk (pgvector)")
            }
            Err(e) => eprintln!("front: loop memory.embed off — table check failed: {e}"),
            Ok(true) => {
                match write::missing_in(&pool, memory_embed::MEMORY_EMBED_PRIVILEGES, &[]).await {
                    Ok(m) if m.is_empty() => {
                        // 「또 적음」 지표의 선택 권한 — 없으면 그 부분만 끈다(임베딩은 돈다).
                        let table = matches!(
                            write::missing_in(
                                &pool,
                                memory_embed::REDUP_TABLE_PRIVILEGES,
                                memory_embed::REDUP_TABLE_SEQUENCES,
                            )
                            .await,
                            Ok(m) if m.is_empty()
                        );
                        let rewrites = matches!(
                            write::missing_in(&pool, memory_embed::REDUP_REVISION_PRIVILEGES, &[]).await,
                            Ok(m) if m.is_empty()
                        );
                        eprintln!(
                            "front: loop memory.embed on (redup table {}, rewrites {})",
                            if table { "on" } else { "off" },
                            if rewrites { "on" } else { "off" }
                        );
                        memory_embed::spawn(
                            gate.clone(),
                            pool.clone(),
                            embedder,
                            memory_embed::Redup { table, rewrites },
                        );
                    }
                    Ok(m) => eprintln!("front: loop memory.embed off — missing privileges {m:?}"),
                    Err(e) => {
                        eprintln!("front: loop memory.embed off — privilege check failed: {e}")
                    }
                }
            }
        }
    }
    // C5c — 보존 기간 정리.
    match write::missing_in(&pool, retention::RETENTION_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            let del = retention::delete_enabled(
                std::env::var("HARKROOM_RETENTION_DELETE").ok().as_deref(),
            );
            eprintln!("front: loop retention on (delete={del})");
            retention::spawn(gate.clone(), pool.clone(), del);
        }
        Ok(m) => eprintln!("front: loop retention off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop retention off — privilege check failed: {e}"),
    }
    // C5c-2a — 위임 idle 끝.
    match write::missing_in(
        &pool,
        mandate_idle::MANDATE_IDLE_PRIVILEGES,
        mandate_idle::MANDATE_IDLE_SEQUENCE_PRIVILEGES,
    )
    .await
    {
        Ok(m) if m.is_empty() => {
            eprintln!("front: loop mandate.idle on");
            mandate_idle::spawn(gate.clone(), pool.clone());
        }
        Ok(m) => eprintln!("front: loop mandate.idle off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop mandate.idle off — privilege check failed: {e}"),
    }
    // C5c-2b — 권한 요청 만료.
    match write::missing_in(
        &pool,
        permission_expire::PERMISSION_EXPIRE_PRIVILEGES,
        permission_expire::PERMISSION_EXPIRE_SEQUENCE_PRIVILEGES,
    )
    .await
    {
        Ok(m) if m.is_empty() => {
            eprintln!("front: loop permission.expire on");
            permission_expire::spawn(gate.clone(), pool.clone());
        }
        Ok(m) => eprintln!("front: loop permission.expire off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop permission.expire off — privilege check failed: {e}"),
    }
    // S5.4 L1 — 위임 기한 스윕. 위임 v2 는 언제나 켬(옛 스위치 `HARKROOM_DELEGATION_V2` 는 걷었다).
    match write::missing_in(
        &pool,
        delegation_deadline::DELEGATION_DEADLINE_PRIVILEGES,
        delegation_deadline::DELEGATION_DEADLINE_SEQUENCE_PRIVILEGES,
    )
    .await
    {
        Ok(m) if m.is_empty() => {
            eprintln!("front: loop delegation.deadline on");
            delegation_deadline::spawn(gate.clone(), pool.clone(), true);
        }
        Ok(m) => eprintln!("front: loop delegation.deadline off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop delegation.deadline off — privilege check failed: {e}"),
    }
    // 막힘 훑기 — 권한과 스위치는 돌 때마다 `core::delegation_stuck::on` 이 본다. 꺼져 있으면 아무 문장도 돌지 않는다.
    delegation_stuck::spawn(gate.clone(), pool.clone());
    // 멈춘 일 훑기 — 권한과 스위치는 돌 때마다 `core::stalled_work::on` 이 본다.
    harkroom_server::loops::stalled_work::spawn(gate.clone(), pool.clone());
    // 되풀이 실패 훑기 — 권한과 스위치는 돌 때마다 `core::failure_repeat::on` 이 본다.
    harkroom_server::loops::failure_repeat::spawn(gate.clone(), pool.clone());
    // C5c-4 — event_outbox 정리(보존 5분이 지난 줄, 1분마다). 문지기 이름 `outbox.prune`.
    match write::missing_in(&pool, outbox_prune::OUTBOX_PRUNE_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: loop outbox.prune on");
            outbox_prune::spawn(gate.clone(), pool.clone());
        }
        Ok(m) => eprintln!("front: loop outbox.prune off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop outbox.prune off — privilege check failed: {e}"),
    }
    // 구독 사용량의 7일 보관 — 스위치 없이 늘 지운다. 문지기 이름 `provider.usage`.
    {
        use harkroom_server::loops::provider_usage as pu;
        match write::missing_in(&pool, pu::PRUNE_PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {
                eprintln!("front: loop provider.usage on");
                pu::spawn(gate.clone(), pool.clone());
            }
            Ok(m) => eprintln!("front: loop provider.usage off — missing privileges {m:?}"),
            Err(e) => eprintln!("front: loop provider.usage off — privilege check failed: {e}"),
        }
    }
    // API 키 사용량 모으기와 90일 보관 — 스위치 없이 늘 돈다. 문지기 이름 `key.usage`.
    {
        use harkroom_server::{core::key_usage::PRIVILEGES, loops::key_usage};
        match write::missing_in(&pool, PRIVILEGES, &[]).await {
            Ok(m) if m.is_empty() => {
                eprintln!("front: loop key.usage on");
                key_usage::spawn(gate.clone(), pool.clone());
            }
            Ok(m) => eprintln!("front: loop key.usage off — missing privileges {m:?}"),
            Err(e) => eprintln!(
                "front: loop key.usage off — privilege check failed ({})",
                db_trace::kind(&e)
            ),
        }
    }
    // decision 4 — avcs 투영(lease·커서·상태 줄). 문지기 이름 `projection`(줄이 없으면 `rust` — 돈다; 바인딩된 repo 가 없으면 할 일이 없다).
    {
        use harkroom_server::loops::projection as pj;
        match write::missing_in(
            &pool,
            pj::PROJECTION_PRIVILEGES,
            pj::PROJECTION_SEQUENCE_PRIVILEGES,
        )
        .await
        {
            Ok(m) if m.is_empty() => {
                eprintln!("front: loop projection on");
                pj::spawn(gate.clone(), pool.clone());
            }
            Ok(m) => eprintln!("front: loop projection off — missing privileges {m:?}"),
            Err(e) => eprintln!("front: loop projection off — privilege check failed: {e}"),
        }
    }
    // S5.4 L1 — 예약 글 발송. 글 쓰기 권한 + 예약 행 표시 칸이 다 있어야 띄운다.
    let post_privs = [
        harkroom_server::core::msg_post::MESSAGE_POST_PRIVILEGES,
        scheduled::SCHEDULED_PRIVILEGES,
    ]
    .concat();
    let seqs = harkroom_server::core::msg_post::MESSAGE_POST_SEQUENCE_PRIVILEGES;
    match write::missing_in(&pool, &post_privs, seqs).await {
        Ok(m) if m.is_empty() => {
            let implicit_ok = matches!(write::missing_in(&pool, harkroom_server::core::implicit_delegation::IMPLICIT_DELEGATION_PRIVILEGES, &[]).await, Ok(m) if m.is_empty());
            eprintln!("front: loop scheduled on");
            scheduled::spawn(gate.clone(), pool.clone(), implicit_ok);
        }
        Ok(m) => eprintln!("front: loop scheduled off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop scheduled off — privilege check failed: {e}"),
    }
    // S5.4 — 자동화 sweep(`loops::automation`, TODO 모두 끝남 #2371). 주인 `automation` 을 `rust` 로 넘기는 것은 운영 판단이다.
    let auto_privs = [
        harkroom_server::core::msg_post::MESSAGE_POST_PRIVILEGES,
        harkroom_server::loops::automation::AUTOMATION_SWEEP_PRIVILEGES,
    ]
    .concat();
    match write::missing_in(&pool, &auto_privs, seqs).await {
        Ok(m) if m.is_empty() => {
            let implicit_ok = matches!(write::missing_in(&pool, harkroom_server::core::implicit_delegation::IMPLICIT_DELEGATION_PRIVILEGES, &[]).await, Ok(m) if m.is_empty());
            use harkroom_server::core::automation_work;
            match write::missing_in(&pool, automation_work::AUTOMATION_WORK_PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => {
                    automation_work::enable();
                    eprintln!("front: automation work record on");
                }
                Ok(m) => {
                    eprintln!("front: automation work record off — missing privileges {m:?}")
                }
                Err(e) => {
                    eprintln!("front: automation work record off — privilege check failed: {e}")
                }
            }
            use harkroom_server::core::automation_speaker;
            match write::missing_in(&pool, automation_speaker::PRIVILEGES, &[]).await {
                Ok(m) if m.is_empty() => automation_speaker::enable_sweep(),
                Ok(m) => eprintln!("front: automation speaker not read — missing privileges {m:?}"),
                Err(e) => {
                    eprintln!("front: automation speaker not read — privilege check failed: {e}")
                }
            }
            eprintln!("front: loop automation on");
            harkroom_server::loops::automation::spawn(gate.clone(), pool.clone(), implicit_ok);
        }
        Ok(m) => eprintln!("front: loop automation off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop automation off — privilege check failed: {e}"),
    }
    // C5c-3a — 백그라운드 회차 닫기. 서버 쪽 백그라운드는 언제나 켬(옛 스위치 `HARKROOM_BACKGROUND_ENABLED` 는 걷었다).
    let bg_on = true;
    match write::missing_in(&pool, bg::BG_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: loop bg on");
            bg::spawn(gate.clone(), pool.clone());
        }
        Ok(m) => eprintln!("front: loop bg off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop bg off — privilege check failed: {e}"),
    }
    // C5e-2 — 푸시 발송. 문지기 이름 `push`.
    match push_sweeper(&pool).await {
        Ok(Some(s)) => {
            eprintln!("front: loop push on");
            // `/healthz` 의 `push` 칸(TS `pushSweeper.health` 와 같은 낱말).
            let _ = harkroom_server::health::PUSH_HEALTH.set(s.health.clone());
            harkroom_server::loops::push::spawn(gate.clone(), s);
        }
        Ok(None) => eprintln!("front: loop push off — APNS_* not set"),
        Err(why) => eprintln!("front: loop push off — {why}"),
    }
    // S5.4 L2 — 답 없는 요청 통지. 문지기 이름 `stale` — 글 올리기 권한과 표시 칸이 다 있어야 띄운다.
    match write::missing_in(
        &pool,
        &[
            harkroom_server::core::msg_post::MESSAGE_POST_PRIVILEGES,
            harkroom_server::loops::stale::STALE_PRIVILEGES,
        ]
        .concat(),
        harkroom_server::core::msg_post::MESSAGE_POST_SEQUENCE_PRIVILEGES,
    )
    .await
    {
        Ok(m) if m.is_empty() => {
            eprintln!("front: loop stale on");
            harkroom_server::loops::stale::spawn(
                gate.clone(),
                harkroom_server::core::msg_post::PostState {
                    read: pool.clone(),
                    write: pool.clone(),
                    implicit_ok: false,
                },
            );
        }
        Ok(m) => eprintln!("front: loop stale off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop stale off — privilege check failed: {e}"),
    }
    // P5 — 스레드 상태 이모지 감시·계획판 감시. 둘 다 이벤트로 돈다 — 루프 전용 허브 하나를 outbox LISTEN(전용 연결 하나)으로 채운다.
    // 문지기 이름 `thread.status`·`thread.plan` — 주인이 rust 일 때만 판정한다(줄이 없으면 rust).
    let status_on = match write::missing_in(
        &pool,
        harkroom_server::loops::thread_status::THREAD_STATUS_PRIVILEGES,
        harkroom_server::loops::thread_status::THREAD_STATUS_SEQUENCE_PRIVILEGES,
    )
    .await
    {
        Ok(m) if m.is_empty() => true,
        Ok(m) => {
            eprintln!("front: loop thread.status off — missing privileges {m:?}");
            false
        }
        Err(e) => {
            eprintln!("front: loop thread.status off — privilege check failed: {e}");
            false
        }
    };
    // 계획판 감시는 시스템 줄(머지 → done 뒤의 「▶ 시작할 수 있는 단계」·자동 진행 깨움)을 글 경로로 올린다 — 글 올리기 권한도 함께 본다.
    let plan_on = match write::missing_in(
        &pool,
        &[
            harkroom_server::core::msg_post::MESSAGE_POST_PRIVILEGES,
            harkroom_server::loops::thread_plan::THREAD_PLAN_PRIVILEGES,
        ]
        .concat(),
        harkroom_server::loops::thread_plan::THREAD_PLAN_SEQUENCE_PRIVILEGES,
    )
    .await
    {
        Ok(m) if m.is_empty() => true,
        Ok(m) => {
            eprintln!("front: loop thread.plan off — missing privileges {m:?}");
            false
        }
        Err(e) => {
            eprintln!("front: loop thread.plan off — privilege check failed: {e}");
            false
        }
    };
    if status_on || plan_on {
        let hub = harkroom_server::core::events::Hub::new();
        let status_events = status_on.then(|| hub.subscribe());
        let plan_events = plan_on.then(|| hub.subscribe());
        harkroom_server::core::events::spawn_outbox_listener(pool.clone(), url.clone(), hub);
        if let Some(events) = status_events {
            eprintln!("front: loop thread.status on");
            harkroom_server::loops::thread_status::spawn(gate.clone(), pool.clone(), events);
        }
        if let Some(events) = plan_events {
            eprintln!("front: loop thread.plan on");
            harkroom_server::loops::thread_plan::spawn(
                gate.clone(),
                harkroom_server::core::msg_post::PostState {
                    read: pool.clone(),
                    write: pool.clone(),
                    implicit_ok: false,
                },
                events,
            );
        }
    }
    // 매일 기억 정리(기본 기능) — 문지기 이름 `memory.daily`. 전역 백그라운드 스위치와 상관없다.
    match write::missing_in(
        &pool,
        harkroom_server::loops::memory_daily::MEMORY_DAILY_PRIVILEGES,
        &[],
    )
    .await
    {
        Ok(m) if m.is_empty() => {
            eprintln!("front: loop memory.daily on");
            harkroom_server::loops::memory_daily::spawn(gate.clone(), pool.clone());
        }
        Ok(m) => eprintln!("front: loop memory.daily off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop memory.daily off — privilege check failed: {e}"),
    }
    // C5c-3b-2 — 백그라운드 회차 생산(distill → cleanup → organize, 1시간에 한 번). 문지기 이름 `bg.produce` — 주인이 rust 일 때만 돈다.
    match write::missing_in(&pool, bg_produce::BG_PRODUCE_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {
            eprintln!("front: loop bg.produce on (enabled={bg_on})");
            bg_produce::spawn(gate, pool, bg_on);
        }
        Ok(m) => eprintln!("front: loop bg.produce off — missing privileges {m:?}"),
        Err(e) => eprintln!("front: loop bg.produce off — privilege check failed: {e}"),
    }
}

/// 푸시 sweeper 를 세운다(C5e-2). `Ok(None)` 은 APNS_* 가 하나도 없음(TS 도 끔). 띄우지 않는 까닭은 `Err` 로 — 값은 싣지 않는다.
/// 넷이 다 맞을 때만: APNS 설정·키를 읽음 · `PUSH_PRIVILEGES` 가 다 있음 · 누출 검사를 TS 와 같게 할 수 있음(키링을 열었거나, 봉인된
/// 비밀이 하나도 없음 — 키링 없이 비밀이 있으면 에이전트 글의 미리보기를 검사 없이 보내게 되므로 띄우지 않는다).
async fn push_sweeper(
    pool: &sqlx::PgPool,
) -> Result<
    Option<
        std::sync::Arc<
            harkroom_server::loops::push::PushSweeper<harkroom_server::push::apns::ApnsTransport>,
        >,
    >,
    String,
> {
    use harkroom_server::push::apns::{ApnsTransport, load_apns_config};
    let Some(cfg) = load_apns_config(|n| std::env::var(n).ok())? else {
        return Ok(None);
    };
    match write::missing_in(pool, harkroom_server::loops::push::PUSH_PRIVILEGES, &[]).await {
        Ok(m) if m.is_empty() => {}
        Ok(m) => return Err(format!("missing privileges {m:?}")),
        Err(e) => return Err(format!("privilege check failed: {e}")),
    }
    let guard = harkroom_server::loops::push::LeakGuard::from_env_verified(pool)
        .await
        .map_err(|e| format!("secret keys: {e}"))?;
    if !guard.is_on() {
        let sealed: bool = sqlx::query_scalar(
            "select exists (select 1 from secret_version where sealed is not null and revoked_at is null)",
        )
        .fetch_one(pool)
        .await
        .map_err(|e| format!("secret check failed: {e}"))?;
        if sealed {
            return Err(
                "sealed secrets exist but secret keys are not loaded (leak check would be skipped)"
                    .into(),
            );
        }
    }
    let transport = ApnsTransport::new(cfg)?;
    Ok(Some(std::sync::Arc::new(
        harkroom_server::loops::push::PushSweeper::new(pool.clone(), transport, guard),
    )))
}

/// 문지기 풀 크기. 이 풀을 쓰는 루프는 22개다(`spawn_loops` 가 띄우는 순서: wake·plan.progress·memory.embed·retention·mandate.idle·
/// permission.expire·delegation.deadline·delegation.stuck·stalled.work·failure.repeat·outbox.prune·provider.usage·projection·scheduled·
/// automation·bg·push·stale·thread.status·thread.plan·memory.daily·bg.produce). `switch.trial` 은 요청용 쓰기 풀을 쓴다.
/// 한 루프는 tick 동안 잠금 연결 하나를 쥐고(`projection` 은 저장소마다 long-poll 이라 오래 쥔다), 쉬는 연결은 [`LOOP_POOL_IDLE`] 뒤 닫힌다.
/// 루프 수보다 작다 — 쓰기 역할의 연결 한도를 아끼려는 것이다. 자리를 10초([`loop_pool_options`]) 안에 못 얻은 루프는 그 회차를 건너뛴다.
/// 올리려면 아래 표의 최대 연결 수가 역할 한도 안인지 먼저 본다.
const LOOP_GATE_CONNECTIONS: u32 = 19;
/// sweep 풀 크기.
const LOOP_SWEEP_CONNECTIONS: u32 = 3;
/// 루프 풀에서 쉬는 연결을 닫기까지 — 가장 긴 루프 주기(retention 1시간)보다 길게 둔다. 짧으면(옛 30초) 주기가 그보다 긴
/// 루프는 tick 마다 연결을 새로 맺는다. 쉬는 연결은 쓰던 것부터 다시 쓰므로 평소 쥐는 수는 tick 이 겹치는 만큼이고,
/// 최대는 풀 크기 그대로다. 오래된 연결은 sqlx `max_lifetime`(기본 30분)으로 갈린다.
const LOOP_POOL_IDLE: std::time::Duration = std::time::Duration::from_secs(65 * 60);

/// 요청이 쓰는 읽기 풀(`DATABASE_URL`, 앞단 읽기 역할) 크기.
const READ_POOL_CONNECTIONS: u32 = 4;
/// 요청이 쓰는 쓰기 풀(`DATABASE_WRITE_URL`, 앞단 쓰기 역할) 크기. s39 B — 2 에서 4 로(운영 쓰기 역할 한도 32).
const WRITE_POOL_CONNECTIONS: u32 = 4;
// 쓰기 역할의 합 — 아래 표의 31(검색 표 작업 포함). 풀을 늘리면 컴파일이 멈춘다: 표와 운영 역할 한도를 같이 고친다.
const _: () = assert!(
    WRITE_POOL_CONNECTIONS
        + harkroom_server::lossy::CONNECTIONS
        + LOOP_GATE_CONNECTIONS
        + LOOP_SWEEP_CONNECTIONS
        + 3
        == 31
);

/// 요청 풀(읽기·쓰기) 설정 — 최대 `max`, **평소 1 개를 쥔다**(`min_connections 1`). 0 이면 한가한 뒤(sqlx 기본 idle 10분)
/// 연결이 다 닫혀 다음 요청이 연결을 새로 맺는 시간만큼 늦는다(s39 측정). 연결 기다리는 시한은 3초(sqlx 기본 30초) —
/// 풀이 막히면 요청이 30초 매달리는 대신 3초 뒤 500 으로 끝난다.
///
/// 파드당 역할별 최대 연결(기동 때 한 번 쓰고 닫는 연결 제외):
///
/// | 역할 | 몫 | 파드 1 | 파드 2 |
/// |---|---|---|---|
/// | 읽기(`DATABASE_URL`) | 읽기 풀 4 + core outbox 리스너 1 + 감시(`db_trace::watch`) 1 | 6 | 12 |
/// | 쓰기(`DATABASE_WRITE_URL`) | 쓰기 풀 4 + 잃어도 되는 쓰기([`harkroom_server::lossy`]) 2 + 루프 문지기 19 + sweep 3 + 루프 outbox 리스너 1 + 감시(`db_trace::watch`) 1 | 30 | 60 |
/// | 쓰기, 검색 표 작업이 돌 때(`HARKROOM_MESSAGE_SEARCH_WORKER=on` 이거나 새 DB) | 위에 1 더 | 31 | 62 |
///
/// 쓰기 역할의 연결 한도는 파드 2(판올림 중 겹침) 칸보다 크게 둔다.
// 파드 2 대에서도 12 까지 — 읽기 풀 + core 리스너 1 + 감시 1. 읽기 역할 한도(운영 14)에 2 를 남긴다. 늘리면 컴파일이 멈춘다.
const _: () = assert!(2 * (READ_POOL_CONNECTIONS + 2) <= 12);
// 자리를 잡고 도는 읽기(스레드 글 목록·받은함·검색·에이전트 폴)를 다 합쳐도 읽기 풀의 일부만 쥔다 — 남은 자리로 인증 확인·
// 가벼운 읽기가 돈다. 갈래마다의 상한은 목록·검색의 합을 넘지 않는다.
const _: () = {
    use harkroom_server::core::{mcp::search::SEARCH_CONCURRENCY, read_gate};
    assert!((read_gate::SEATED_MAX as u32) < READ_POOL_CONNECTIONS);
    assert!(SEARCH_CONCURRENCY <= read_gate::HEAVY_CONCURRENCY);
    assert!(read_gate::LIST_CONCURRENCY <= read_gate::HEAVY_CONCURRENCY);
};

fn request_pool_options(max: u32) -> sqlx::postgres::PgPoolOptions {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(max)
        .min_connections(1)
        .acquire_timeout(std::time::Duration::from_secs(3))
}

/// 루프 풀(문지기·sweep) 설정 — 최대 `max`, 평소 0 개(`min_connections 0`)로 시작해 쉬는 연결은 [`LOOP_POOL_IDLE`] 뒤 닫는다.
/// 풀 크기(최대)는 그대로라 루프가 겹칠 때 쓸 몫은 줄지 않는다.
fn loop_pool_options(max: u32) -> sqlx::postgres::PgPoolOptions {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(max)
        .min_connections(0)
        .idle_timeout(LOOP_POOL_IDLE)
        .acquire_timeout(std::time::Duration::from_secs(10))
}

/// Ctrl-C 또는 SIGTERM 에서 멈춘다. 컨테이너에서 이 바이너리는 PID 1 이라 처리기가 없는 SIGTERM 은 무시되고,
/// k8s·`docker stop` 은 유예 시간을 다 기다린 뒤 SIGKILL 로 끊는다(롤링 배포마다 그만큼 늦어진다).
async fn shutdown() {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    // 기다리던 MCP 긴 폴을 걷어낸다(TS `lifecycle.onDrain`) — 아니면 graceful shutdown 이 최대 25초 붙잡힌다.
    harkroom_server::core::mcp::inbox_poll::begin_drain();
}

#[cfg(test)]
mod loop_pool_tests {
    use super::*;

    /// 루프 풀은 평소 연결을 쥐지 않고(최소 0), 쉬는 연결은 가장 긴 루프 주기보다 오래 두며, 최대 크기는 그대로다.
    #[test]
    fn loop_pools_start_empty_and_keep_idle_past_longest_tick() {
        use harkroom_server::loops::*;
        for max in [LOOP_GATE_CONNECTIONS, LOOP_SWEEP_CONNECTIONS] {
            let o = loop_pool_options(max);
            assert_eq!(o.get_max_connections(), max);
            assert_eq!(o.get_min_connections(), 0);
            assert_eq!(o.get_idle_timeout(), Some(LOOP_POOL_IDLE));
        }
        for every in [
            wake::WAKE_SWEEP_INTERVAL,
            plan_progress::PLAN_PROGRESS_INTERVAL,
            retention::RETENTION_SWEEP_INTERVAL,
            retention::RETENTION_FIRST_DELAY,
            mandate_idle::MANDATE_IDLE_SWEEP_INTERVAL,
            memory_embed::MEMORY_EMBED_INTERVAL,
            permission_expire::PERMISSION_EXPIRE_SWEEP_INTERVAL,
            delegation_deadline::DELEGATION_SWEEP_INTERVAL,
            delegation_stuck::DELEGATION_STUCK_INTERVAL,
            stalled_work::STALLED_WORK_INTERVAL,
            failure_repeat::FAILURE_REPEAT_INTERVAL,
            outbox_prune::OUTBOX_PRUNE_INTERVAL,
            projection::POLL,
            scheduled::SWEEP_INTERVAL,
            automation::SWEEP_INTERVAL,
            bg::BG_SWEEP_INTERVAL,
            push::PUSH_SWEEP_INTERVAL,
            stale::STALE_SWEEP_INTERVAL,
        ] {
            assert!(
                LOOP_POOL_IDLE > every,
                "idle {LOOP_POOL_IDLE:?} <= tick {every:?}"
            );
        }
    }

    /// 요청 풀(읽기·쓰기)은 평소 연결 1 개를 쥐고, 쓰기 풀은 4, 연결 기다리는 시한은 3초다(s39 B).
    #[test]
    fn request_pools_keep_one_connection() {
        for max in [READ_POOL_CONNECTIONS, WRITE_POOL_CONNECTIONS] {
            let o = request_pool_options(max);
            assert_eq!(o.get_max_connections(), max);
            assert_eq!(o.get_min_connections(), 1);
            assert_eq!(o.get_acquire_timeout(), std::time::Duration::from_secs(3));
        }
        assert_eq!(READ_POOL_CONNECTIONS, 4);
        assert_eq!(WRITE_POOL_CONNECTIONS, 4);
    }
}

#[cfg(test)]
mod grant_tests {
    #[test]
    fn require_grants_is_opt_in() {
        assert!(!super::require_grants(None));
        assert!(!super::require_grants(Some("0")));
        assert!(!super::require_grants(Some("")));
        assert!(super::require_grants(Some("1")));
        assert!(super::require_grants(Some("true")));
    }
}

/// `main` 이 스위치를 다 맞춘 뒤에 서버 루프를 띄우는지 소스 순서로 본다(실제로 뜨는 모습은 `tests/startup_order.rs`).
#[cfg(test)]
mod startup_order_tests {
    /// 이 이름은 상태 보기용이라 루프 뒤에 와도 된다.
    const AFTER_LOOPS_OK: &[&str] = &["direct::set_process_info("];

    fn sets_switch(line: &str) -> bool {
        (line.contains("enable(") || line.contains("enable_") || line.contains("::set_"))
            && !AFTER_LOOPS_OK.iter().any(|ok| line.contains(ok))
    }

    fn starts_loop(line: &str) -> bool {
        line.contains("spawn_loops(") || (line.contains("loops::") && line.contains("::spawn("))
    }

    /// `main` 본문의 (줄 번호, 줄) — 주석은 뺀다.
    fn main_body(source: &str) -> Vec<(usize, &str)> {
        source
            .lines()
            .enumerate()
            .skip_while(|(_, l)| *l != "async fn main() {")
            .take_while(|(_, l)| *l != "}")
            .map(|(i, l)| (i + 1, l.trim()))
            .filter(|(_, l)| !l.starts_with("//"))
            .collect()
    }

    /// 첫 루프보다 뒤에서 켜는 줄.
    fn late(source: &str) -> Vec<(usize, &str)> {
        let body = main_body(source);
        let first = body
            .iter()
            .position(|(_, l)| starts_loop(l))
            .expect("main starts no loop");
        body[first..]
            .iter()
            .filter(|(_, l)| sets_switch(l))
            .copied()
            .collect()
    }

    #[test]
    fn loops_start_after_every_switch_is_set() {
        let source = include_str!("main.rs");
        let body = main_body(source);
        // 훑기가 망가져 아무것도 못 찾는 것을 통과로 읽지 않는다.
        assert!(body.iter().filter(|(_, l)| sets_switch(l)).count() > 40);
        assert_eq!(body.iter().filter(|(_, l)| starts_loop(l)).count(), 2);
        let late = late(source);
        assert!(
            late.is_empty(),
            "set these before the loops start: {late:?}"
        );
    }

    #[test]
    fn a_switch_after_the_loops_is_found() {
        let source = "async fn main() {\n    a::enable();\n    spawn_loops(e).await;\n    Ok(m) => b::enable(),\n    // c::enable()\n    direct::set_process_info(i);\n}\n";
        assert_eq!(late(source), [(4, "Ok(m) => b::enable(),")]);
    }
}
