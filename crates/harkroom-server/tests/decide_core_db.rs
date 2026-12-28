//! C3b-3a 판정 코어(`core::decide_core`)를 실제 Postgres 로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다
//! (CI `db-tests` 의 `scripts/db-tests.sh` 가 마이그레이션을 다 적용한 DB 를 넘긴다).
//!
//! - `locks_*`: 동시성 — 판정이 근거 줄을 잠근 채 **이기면** 명단 빼기·게스트 강등·비활성·채널 삭제·에이전트 삭제가 기다리고,
//!   그 쓰기가 **먼저면** 판정이 기다렸다가 거절(`ok: None`)로 끝나는지. 잠금을 끄면(`Checks.lock = false`) 기다리지 않음을 함께 본다
//!   — 시험이 잠금 제거를 잡는지(망가뜨리기).
//! - `retry_*`: 40P01·55P03 이면 한 번만 다시 하고, 또 나면 `Exhausted`(호출자 `internal`).
//! - `decides_by_scope_actor_and_channel`: 누가 카드를 정할 수 있나 — 범위·스위치·꺼진 에이전트 × 사람 × 채널의 모든 조합을 적어 둔 답과
//!   맞춰 본다. 검사 하나를 끄면(`Checks`) 그 검사가 막던 조합만 열리는지도 함께 본다.
use harkroom_server::core::decide_core::{
    Checks, DecideScope, LockRetryError, Verdict, has_lock_fn_privilege, is_retryable_lock_error,
    lock_basis, lock_request, may_decide_for_locked, may_decide_for_unlocked, may_decide_for_with,
    retry_lock_once,
};
use harkroom_server::core::decide_stage::Need;
use serde_json::{Value, json};
use sqlx::{PgPool, Postgres, Transaction};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

fn db_url() -> Option<String> {
    match std::env::var("HARKROOM_TEST_DATABASE_URL") {
        Ok(u) => Some(u),
        Err(_) => {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            None
        }
    }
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

async fn account(pool: &PgPool, handle: &str, kind: &str, role: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, $3) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .bind(role)
    .fetch_one(pool)
    .await
    .unwrap()
}

struct Fx {
    owner: String,
    actor: String,
    agent: String,
    channel: String,
}

/// 소유자 O·사람 H(명단·채널 멤버)·에이전트 A(범위 `scope`)·공개 채널 C.
async fn fixture(pool: &PgPool, scope: &str) -> Fx {
    let t = tag();
    let owner = account(pool, &format!("dc-o-{t}"), "human", "member").await;
    let actor = account(pool, &format!("dc-h-{t}"), "human", "member").await;
    let agent = account(pool, &format!("dc-a-{t}"), "agent", "member").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id, invoke_scope) values ($1::uuid, $2::uuid, $3)",
    )
    .bind(&agent)
    .bind(&owner)
    .bind(scope)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("insert into agent_invoker(agent_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&agent)
        .bind(&actor)
        .execute(pool)
        .await
        .unwrap();
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ($1, 'standard') returning id::text",
    )
    .bind(format!("dc-c-{t}"))
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&channel)
        .bind(&actor)
        .execute(pool)
        .await
        .unwrap();
    Fx {
        owner,
        actor,
        agent,
        channel,
    }
}

/// 판정과 동시에 들어오는 쓰기 — TS 의 그 경로가 쓰는 문장 꼴(첫 문장이 판정과 부딪는 자리).
fn writer(kind: &str, f: &Fx) -> Vec<(&'static str, Vec<String>)> {
    let a = f.agent.clone();
    let h = f.actor.clone();
    let c = f.channel.clone();
    let q = |s: &'static str, b: Vec<String>| (s, b);
    match kind {
        // `setInvoker` — 명단에서 빼기.
        "list" => vec![q(
            "delete from agent_invoker where agent_id = $1::uuid and account_id = $2::uuid",
            vec![a, h],
        )],
        // `grantRoutes.ts` role 바꾸기 — 키 아닌 칸 UPDATE.
        "guest" => vec![q(
            "update account set role = 'guest' where id = $1::uuid",
            vec![h],
        )],
        "disable" => vec![q(
            "update account set disabled_at = now() where id = $1::uuid",
            vec![h],
        )],
        // `channels.ts` 채널 삭제 — channel for update 가 먼저.
        "channel_delete" => vec![
            q(
                "select id from channel where id = $1::uuid for update",
                vec![c.clone()],
            ),
            q(
                "delete from channel_member where channel_id = $1::uuid",
                vec![c.clone()],
            ),
            q("delete from channel where id = $1::uuid", vec![c]),
        ],
        // `accountDeletion.ts` 에이전트 삭제 — account for update 가 먼저.
        "agent_delete" => vec![
            q(
                "select id from account where id = $1::uuid for update",
                vec![a.clone()],
            ),
            q(
                "delete from agent_invoker where agent_id = $1::uuid",
                vec![a.clone()],
            ),
            q(
                "update account set deleted_at = now(), disabled_at = coalesce(disabled_at, now()) where id = $1::uuid",
                vec![a],
            ),
        ],
        o => panic!("writer {o}"),
    }
}

async fn run_writer(
    tx: &mut Transaction<'_, Postgres>,
    stmts: &[(&'static str, Vec<String>)],
) -> sqlx::Result<()> {
    for (s, binds) in stmts {
        let mut q = sqlx::query(*s);
        for b in binds {
            q = q.bind(b);
        }
        q.execute(&mut **tx).await?;
    }
    Ok(())
}

/// 그 쓰기가 어느 범위에서 판정을 가르는가(채널 삭제는 채널 범위, 나머지는 명단 범위 — 명단 빼기가 판정을 바꾸게).
fn scope_for(kind: &str) -> &'static str {
    if kind == "channel_delete" {
        "channel"
    } else {
        "list"
    }
}

const KINDS: [&str; 5] = ["list", "guest", "disable", "channel_delete", "agent_delete"];

/// 판정이 먼저 잠그면 쓰기가 기다리는가(`lock_timeout` 으로 55P03 이 나면 기다린 것).
async fn writer_waits_for_decision(pool: &PgPool, kind: &str, checks: Checks) -> bool {
    let f = fixture(pool, scope_for(kind)).await;
    let mut d = pool.begin().await.unwrap();
    let v = may_decide_for_with(&mut d, &f.agent, &f.actor, Some(&f.channel), checks)
        .await
        .unwrap();
    assert_eq!(
        v.ok,
        Some(false),
        "{kind}: 픽스처는 소유자 아닌 결정권자여야 한다"
    );
    let mut w = pool.begin().await.unwrap();
    sqlx::query("set local lock_timeout = '300ms'")
        .execute(&mut *w)
        .await
        .unwrap();
    let r = run_writer(&mut w, &writer(kind, &f)).await;
    w.rollback().await.unwrap();
    d.rollback().await.unwrap();
    match r {
        Ok(()) => false,
        Err(e) if is_retryable_lock_error(&e) => true,
        Err(e) => panic!("{kind}: writer failed otherwise: {e}"),
    }
}

#[tokio::test]
async fn locks_decision_wins_writer_waits() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    for kind in KINDS {
        assert!(
            writer_waits_for_decision(&pool, kind, Checks::default()).await,
            "{kind}: 판정이 잠근 근거 줄을 쓰기가 기다려야 한다"
        );
        // 망가뜨리기: 잠금을 끄면 쓰기가 기다리지 않는다 → 위 단언이 빨개진다.
        let off = Checks {
            lock: false,
            ..Checks::default()
        };
        assert!(
            !writer_waits_for_decision(&pool, kind, off).await,
            "{kind}: 잠금을 끄면 기다리지 않아야(시험이 잠금 제거를 잡는다)"
        );
    }
}

#[tokio::test]
async fn locks_writer_wins_decision_waits_then_forbidden() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    for kind in KINDS {
        let f = fixture(&pool, scope_for(kind)).await;
        let mut w = pool.begin().await.unwrap();
        run_writer(&mut w, &writer(kind, &f)).await.unwrap();
        let p = pool.clone();
        let (agent, actor, channel) = (f.agent.clone(), f.actor.clone(), f.channel.clone());
        let decide = tokio::spawn(async move {
            let mut d = p.begin().await.unwrap();
            let v = may_decide_for_locked(&mut d, &agent, &actor, Some(&channel), Need::stage(3))
                .await
                .unwrap();
            d.rollback().await.unwrap();
            v
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            !decide.is_finished(),
            "{kind}: 쓰기가 쥔 줄을 판정이 기다려야 한다"
        );
        w.commit().await.unwrap();
        let v = tokio::time::timeout(Duration::from_secs(10), decide)
            .await
            .expect("decision finished")
            .unwrap();
        assert_eq!(v.ok, None, "{kind}: 쓰기 뒤의 판정은 거절이어야 한다");
        // 소유자는 그대로 정할 수 있다(에이전트 삭제는 소유자도 남는다 — TS 와 같게 소유자 판정이 먼저).
        if kind != "channel_delete" {
            let mut d = pool.begin().await.unwrap();
            let o =
                may_decide_for_locked(&mut d, &f.agent, &f.owner, Some(&f.channel), Need::stage(3))
                    .await
                    .unwrap();
            d.rollback().await.unwrap();
            assert_eq!(o.ok, Some(true), "{kind}: owner");
        }
    }
}

#[tokio::test]
async fn retry_once_then_exhausted() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    let f = fixture(&pool, "list").await;
    // 쓰기 쪽이 행위자 account 를 쥐고 있다 → 판정의 잠금이 55P03.
    let mut hold = pool.begin().await.unwrap();
    sqlx::query("select id from account where id = $1::uuid for update")
        .bind(&f.actor)
        .execute(&mut *hold)
        .await
        .unwrap();
    let tries = Arc::new(AtomicUsize::new(0));
    let attempt = |release_after_first: bool| {
        let pool = pool.clone();
        let tries = tries.clone();
        let (agent, actor, channel) = (f.agent.clone(), f.actor.clone(), f.channel.clone());
        move || {
            let pool = pool.clone();
            let tries = tries.clone();
            let (agent, actor, channel) = (agent.clone(), actor.clone(), channel.clone());
            async move {
                let n = tries.fetch_add(1, Ordering::SeqCst);
                let mut d = pool.begin().await?;
                let timeout = if release_after_first && n > 0 {
                    "set local lock_timeout = '5s'"
                } else {
                    "set local lock_timeout = '200ms'"
                };
                sqlx::query(timeout).execute(&mut *d).await?;
                let v =
                    may_decide_for_locked(&mut d, &agent, &actor, Some(&channel), Need::stage(3))
                        .await?;
                d.rollback().await?;
                Ok::<Verdict, sqlx::Error>(v)
            }
        }
    };
    // 두 번 다 막힘 → Exhausted, 정확히 두 번.
    match retry_lock_once(attempt(false)).await {
        Err(LockRetryError::Exhausted(e)) => assert!(is_retryable_lock_error(&e)),
        other => panic!("expected Exhausted, got {other:?}"),
    }
    assert_eq!(tries.load(Ordering::SeqCst), 2);
    // 첫 시도만 막히고 그 사이 풀림 → 두 번째에 성공.
    tries.store(0, Ordering::SeqCst);
    let release = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(400)).await;
        hold.rollback().await.unwrap();
    });
    let v = retry_lock_once(attempt(true)).await.unwrap();
    release.await.unwrap();
    assert_eq!(v.ok, Some(false));
    assert_eq!(tries.load(Ordering::SeqCst), 2);
    // 잠금 오류가 아니면 다시 하지 않는다.
    let once = AtomicUsize::new(0);
    let r: Result<(), _> = retry_lock_once(|| {
        once.fetch_add(1, Ordering::SeqCst);
        let pool = pool.clone();
        async move {
            sqlx::query("select 1/0").execute(&pool).await?;
            Ok(())
        }
    })
    .await;
    assert!(matches!(r, Err(LockRetryError::Other(_))));
    assert_eq!(once.load(Ordering::SeqCst), 1);
}

/// (사람, 채널) 조합.
type Pairs = &'static [(&'static str, &'static str)];
/// 에이전트마다 정할 수 있는 조합.
type Table = &'static [(&'static str, Pairs)];

/// 누가 카드를 정할 수 있나 — 에이전트 일곱(범위 넷·스위치 끔 둘·꺼짐) × 사람 일곱 × 채널 넷(공개·비공개·DM·없음)의 답을 모두 본다.
/// 소유자는 언제나 소유자로 정하고, 그 밖에는 아래 `open` 에 적은 조합만 정한다(적지 않은 조합은 거절이다).
/// 단계별 결정 스위치(`HARKROOM_DECIDE_STAGE`)가 꺼졌을 때의 규칙이다 — 켰을 때는 `tests/decide_stage.rs` 가 본다.
#[tokio::test]
async fn decides_by_scope_actor_and_channel() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    let t = tag();
    let who = |n: &str| format!("dk-{n}-{t}");

    // member 는 채널 셋의 멤버, outsider 는 어디에도 없고, listed·guest·off 는 모든 에이전트의 명단에 있다.
    let mut actors: Vec<(&str, String)> = vec![];
    for (name, kind, role) in [
        ("owner", "human", "member"),
        ("member", "human", "member"),
        ("outsider", "human", "member"),
        ("listed", "human", "member"),
        ("guest", "human", "guest"),
        ("off", "human", "member"),
        ("bot", "agent", "member"),
    ] {
        actors.push((name, account(&pool, &who(name), kind, role).await));
    }
    let id = |n: &str| actors.iter().find(|(a, _)| *a == n).unwrap().1.clone();
    let owner = id("owner");
    let disable = "update account set disabled_at = now() where id = $1::uuid";
    sqlx::query(disable)
        .bind(id("off"))
        .execute(&pool)
        .await
        .unwrap();

    let mut agents: Vec<(&str, String, DecideScope)> = vec![];
    for (name, scope, user_decide, shown) in [
        ("a-owner", "owner", true, DecideScope::Owner),
        ("a-list", "list", true, DecideScope::List),
        ("a-channel", "channel", true, DecideScope::Channel),
        ("a-community", "community", true, DecideScope::Community),
        ("a-switch", "community", false, DecideScope::SwitchOff),
        ("a-listswitch", "list", false, DecideScope::SwitchOff),
        ("a-off", "community", true, DecideScope::Community),
    ] {
        let agent = account(&pool, &who(name), "agent", "member").await;
        sqlx::query(
            "insert into agent_config(account_id, owner_account_id, invoke_scope, user_decide) \
             values ($1::uuid, $2::uuid, $3, $4)",
        )
        .bind(&agent)
        .bind(&owner)
        .bind(scope)
        .bind(user_decide)
        .execute(&pool)
        .await
        .unwrap();
        for a in ["listed", "guest", "off"] {
            sqlx::query(
                "insert into agent_invoker(agent_id, account_id) values ($1::uuid, $2::uuid)",
            )
            .bind(&agent)
            .bind(id(a))
            .execute(&pool)
            .await
            .unwrap();
        }
        if name == "a-off" {
            sqlx::query(disable)
                .bind(&agent)
                .execute(&pool)
                .await
                .unwrap();
        }
        agents.push((name, agent, shown));
    }

    let mut channels: Vec<(&str, Option<String>)> = vec![("none", None)];
    for (name, kind, visibility, members) in [
        (
            "public",
            "standard",
            "public",
            &["member", "guest", "off", "bot"][..],
        ),
        (
            "private",
            "standard",
            "private",
            &["member", "guest", "off", "bot"][..],
        ),
        ("dm", "dm", "private", &["member", "listed"][..]),
    ] {
        let channel: String = sqlx::query_scalar(
            "insert into channel(name, kind, visibility) values ($1, $2, $3) returning id::text",
        )
        .bind((kind != "dm").then(|| who(name)))
        .bind(kind)
        .bind(visibility)
        .fetch_one(&pool)
        .await
        .unwrap();
        for m in members {
            sqlx::query(
                "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
            )
            .bind(&channel)
            .bind(id(m))
            .execute(&pool)
            .await
            .unwrap();
        }
        channels.push((name, Some(channel)));
    }

    // 소유자가 아닌데 정할 수 있는 조합 전부(에이전트, 사람, 채널).
    const LIST: Pairs = &[("listed", "public"), ("listed", "dm")];
    const CHANNEL: Pairs = &[("member", "public"), ("member", "private")];
    const COMMUNITY: Pairs = &[
        ("member", "public"),
        ("member", "private"),
        ("member", "dm"),
        ("outsider", "public"),
        ("listed", "public"),
        ("listed", "dm"),
    ];
    const GUEST: Pairs = &[("guest", "public"), ("guest", "private")];
    let open: Table = &[
        ("a-list", LIST),
        ("a-channel", CHANNEL),
        ("a-community", COMMUNITY),
    ];
    let normal = Checks::default();
    // 검사 하나를 끄면 더 열리는 조합 — 그 검사가 실제로 막고 있던 것이다.
    let variants: [(&str, Checks, Table); 4] = [
        ("그대로", normal, &[]),
        (
            "범위 검사 끔",
            Checks {
                scope: false,
                ..normal
            },
            &[
                ("a-owner", COMMUNITY),
                ("a-list", COMMUNITY),
                ("a-channel", COMMUNITY),
            ],
        ),
        (
            "게스트 검사 끔",
            Checks {
                guest: false,
                ..normal
            },
            &[
                ("a-list", GUEST),
                ("a-channel", GUEST),
                ("a-community", GUEST),
            ],
        ),
        (
            "스위치 검사 끔",
            Checks {
                switch: false,
                ..normal
            },
            &[("a-switch", COMMUNITY), ("a-listswitch", LIST)],
        ),
    ];
    let has = |table: Table, agent: &str, actor: &str, channel: &str| {
        table
            .iter()
            .any(|(a, pairs)| *a == agent && pairs.contains(&(actor, channel)))
    };
    for (variant, checks, more) in variants {
        for (agent, agent_id, shown) in &agents {
            for (actor, actor_id) in &actors {
                for (channel, channel_id) in &channels {
                    let ok = if *actor == "owner" {
                        Some(true)
                    } else {
                        (has(open, agent, actor, channel) || has(more, agent, actor, channel))
                            .then_some(false)
                    };
                    let want = Verdict {
                        ok,
                        owner: Some(owner.clone()),
                        scope: Some(shown.clone()),
                    };
                    let mut d = pool.begin().await.unwrap();
                    let got = may_decide_for_with(
                        &mut d,
                        agent_id,
                        actor_id,
                        channel_id.as_deref(),
                        checks,
                    )
                    .await
                    .unwrap();
                    assert_eq!(got, want, "{variant}: {agent} · {actor} · {channel}");
                    // 카드를 정하는 경로와 버튼을 그릴지 보는 경로도 같은 답이다.
                    if variant == "그대로" {
                        let need = Need::stage(3);
                        let ch = channel_id.as_deref();
                        let locked = may_decide_for_locked(&mut d, agent_id, actor_id, ch, need)
                            .await
                            .unwrap();
                        assert_eq!(locked, want, "결정: {agent} · {actor} · {channel}");
                        let unlocked =
                            may_decide_for_unlocked(&mut d, agent_id, actor_id, ch, need)
                                .await
                                .unwrap();
                        assert_eq!(unlocked, want, "보기: {agent} · {actor} · {channel}");
                    }
                    d.rollback().await.unwrap();
                }
            }
        }
    }
}

/// 잠그는 select(`for share`·`for key share`)는 PG 에서 그 표의 **UPDATE 권한(칸 하나 이상)**을 요구한다. 읽기 권한만 가진 역할은
/// 판정 잠금에서 42501 로 막힌다 — 3b·3c 의 「두 겹 잠금」 권한 목록에 잠그는 표마다 UPDATE 칸이 들어가야 한다는 근거.
/// A안(security) — 읽기만 가진 역할은 잠금 함수의 EXECUTE 가 없으면 `has_lock_fn_privilege` 가 거짓이고(→ 풀 `None`, TS),
/// EXECUTE 만 받으면 다섯 표의 UPDATE 칸 없이도 잠근다. 표를 직접 `for share` 하는 것은 여전히 42501(칸을 주지 않았다는 증거).
#[tokio::test]
async fn lock_fn_privilege_gates_rust() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    let f = fixture(&pool, "list").await;
    let role = format!("dc_ro_{}", tag());
    for q in [
        format!("create role {role} login password '{role}' nosuperuser"),
        format!("grant pg_read_all_data to {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&pool)
            .await
            .unwrap();
    }
    let mut u = url::Url::parse(&url).unwrap();
    u.set_username(&role).unwrap();
    u.set_password(Some(&role)).unwrap();
    let ro = PgPool::connect(u.as_str()).await.unwrap();
    // EXECUTE 없음(PUBLIC 회수) → 거짓 · 부르면 42501.
    assert!(!has_lock_fn_privilege(&ro).await.unwrap());
    let mut d = ro.begin().await.unwrap();
    let e = lock_basis(&mut d, &f.agent, &f.actor, Some(&f.channel))
        .await
        .expect_err("no EXECUTE");
    assert_eq!(
        e.as_database_error().and_then(|x| x.code()).as_deref(),
        Some("42501"),
        "{e}"
    );
    d.rollback().await.unwrap();
    // EXECUTE 만 줌 → 참 · 판정까지 됨 · 표 직접 잠금은 여전히 42501.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "grant execute on function permission_decide_lock(uuid, uuid, uuid) to {role}"
    )))
    .execute(&pool)
    .await
    .unwrap();
    assert!(has_lock_fn_privilege(&ro).await.unwrap());
    let mut d = ro.begin().await.unwrap();
    let v = may_decide_for_locked(&mut d, &f.agent, &f.actor, Some(&f.channel), Need::stage(3))
        .await
        .unwrap();
    assert_eq!(v.ok, Some(false));
    let e = sqlx::query("select id from channel where id = $1::uuid for share")
        .bind(&f.channel)
        .execute(&mut *d)
        .await
        .expect_err("table lock still needs UPDATE");
    assert_eq!(
        e.as_database_error().and_then(|x| x.code()).as_deref(),
        Some("42501")
    );
    d.rollback().await.unwrap();
    ro.close().await;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "revoke execute on function permission_decide_lock(uuid, uuid, uuid) from {role}"
    )))
    .execute(&pool)
    .await
    .unwrap();
}

/// 권한 카드 하나(에이전트가 쓴 카드 글 + 그 요청 줄).
async fn request_with_card(pool: &PgPool, f: &Fx) -> (String, String) {
    let card: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, meta) \
         values ($1::uuid, $2::uuid, 'card', 'user', '{\"kind\":\"ask\",\"permissionRequest\":{}}'::jsonb) returning id::text",
    )
    .bind(&f.channel)
    .bind(&f.agent)
    .fetch_one(pool)
    .await
    .unwrap();
    let req: String = sqlx::query_scalar(
        "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, card_message_id, expires_at) \
         values ($1::uuid, 'tool', 'Bash(x)', 'r', $2::uuid, $3::uuid, $3::uuid, now() + interval '1 hour') returning id::text",
    )
    .bind(&f.agent)
    .bind(&f.channel)
    .bind(&card)
    .fetch_one(pool)
    .await
    .unwrap();
    (req, card)
}

/// 채널 삭제의 전체 꼴 — channel for update → member → message(→ 요청 줄 card_message_id null) → channel(→ 요청 줄 cascade).
fn channel_delete_full(c: &str) -> Vec<(&'static str, Vec<String>)> {
    vec![
        (
            "select id from channel where id = $1::uuid for update",
            vec![c.into()],
        ),
        (
            "delete from channel_member where channel_id = $1::uuid",
            vec![c.into()],
        ),
        (
            "delete from message where channel_id = $1::uuid",
            vec![c.into()],
        ),
        ("delete from channel where id = $1::uuid", vec![c.into()]),
    ]
}

/// security C3b-3 조건 ② — 요청 줄 `for update` 까지 잡은 결정과 채널 삭제(message DELETE 포함)를 동시에 돌려도 교착(40P01)이 없다.
/// 두 차례: 결정이 먼저(삭제가 기다렸다가 끝남) · 삭제가 먼저(결정이 기다렸다가 요청 줄이 사라짐 → `None`).
#[tokio::test]
async fn deny_vs_channel_delete_no_deadlock() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    // 1) 결정이 먼저.
    let f = fixture(&pool, "channel").await;
    let (req, card) = request_with_card(&pool, &f).await;
    let mut d = pool.begin().await.unwrap();
    lock_basis(&mut d, &f.agent, &f.actor, Some(&f.channel))
        .await
        .unwrap();
    let r = lock_request(&mut d, &req)
        .await
        .unwrap()
        .expect("request row");
    assert_eq!(r.card_message_id.as_deref(), Some(card.as_str()));
    let p = pool.clone();
    let c = f.channel.clone();
    let w = tokio::spawn(async move {
        let mut w = p.begin().await.unwrap();
        sqlx::query("set local lock_timeout = '5s'")
            .execute(&mut *w)
            .await
            .unwrap();
        let r = run_writer(&mut w, &channel_delete_full(&c)).await;
        if r.is_ok() {
            w.commit().await.unwrap();
        }
        r
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !w.is_finished(),
        "channel delete must wait for the decision"
    );
    // 3b 의 쓰기 꼴: 요청 줄 → 카드 글(expirePermissionRequests 와 같은 차례).
    sqlx::query(
        "update permission_request set status = 'denied', decided_at = now() where id = $1::uuid",
    )
    .bind(&req)
    .execute(&mut *d)
    .await
    .unwrap();
    sqlx::query("update message set meta = meta || '{\"x\":1}'::jsonb where id = $1::uuid")
        .bind(&card)
        .execute(&mut *d)
        .await
        .unwrap();
    d.commit().await.unwrap();
    w.await
        .unwrap()
        .expect("channel delete finishes without 40P01");

    // 2) 삭제가 먼저 — message·channel 까지 지운 채 커밋 전, 결정이 들어온다.
    let f = fixture(&pool, "channel").await;
    let (req, _) = request_with_card(&pool, &f).await;
    let mut w = pool.begin().await.unwrap();
    run_writer(&mut w, &channel_delete_full(&f.channel))
        .await
        .unwrap();
    let p = pool.clone();
    let (a, h, c, rq) = (
        f.agent.clone(),
        f.actor.clone(),
        f.channel.clone(),
        req.clone(),
    );
    let d = tokio::spawn(async move {
        let mut d = p.begin().await.unwrap();
        sqlx::query("set local lock_timeout = '5s'")
            .execute(&mut *d)
            .await
            .unwrap();
        lock_basis(&mut d, &a, &h, Some(&c)).await?;
        let r = lock_request(&mut d, &rq).await?;
        d.rollback().await.unwrap();
        Ok::<_, sqlx::Error>(r)
    });
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !d.is_finished(),
        "decision must wait for the channel delete"
    );
    w.commit().await.unwrap();
    let r = d.await.unwrap().expect("decision finishes without 40P01");
    assert!(r.is_none(), "request row went with the channel");
}

// ───────────── C3b-3b 거절 ─────────────
use harkroom_server::core::decide_core::{DenyArgs, DenyOutcome, decide_deny, deny_pool};

/// 거절이 요청 줄·카드 글·감사를 한 번에 쓰고, 다시 누르면 `already_decided`, 남이 누르면 `forbidden`(아무것도 안 씀).
#[tokio::test]
async fn deny_writes_request_card_audit_together() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    let f = fixture(&pool, "list").await;
    let (req, card) = request_with_card(&pool, &f).await;
    // 명단 밖 사람 → forbidden, 줄은 pending 그대로.
    let stranger = account(&pool, &format!("dc-s-{}", tag()), "human", "member").await;
    let out = decide_deny(
        &pool,
        DenyArgs {
            agent_id: &f.agent,
            request_id: &req,
            actor_id: &stranger,
            bundle_message_id: None,
            mirror_message_id: None,
            chat: None,
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(
            out,
            DenyOutcome::Refused {
                status: 403,
                code: "forbidden",
                ..
            }
        ),
        "{out:?}"
    );
    let st: String =
        sqlx::query_scalar("select status from permission_request where id = $1::uuid")
            .bind(&req)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(st, "pending");
    // 다른 에이전트 경로 → not_found.
    let out = decide_deny(
        &pool,
        DenyArgs {
            agent_id: &f.owner,
            request_id: &req,
            actor_id: &f.actor,
            bundle_message_id: None,
            mirror_message_id: None,
            chat: None,
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(out, DenyOutcome::Refused { status: 404, .. }),
        "{out:?}"
    );
    // 명단의 사람(소유자 아님) → 거절됨.
    let out = decide_deny(
        &pool,
        DenyArgs {
            agent_id: &f.agent,
            request_id: &req,
            actor_id: &f.actor,
            bundle_message_id: Some(&card),
            mirror_message_id: None,
            chat: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        DenyOutcome::Denied {
            card_message_id: Some(card.clone()),
            as_owner: false
        }
    );
    let (st, by, ge, gm): (String, Option<String>, Option<String>, Option<String>) = sqlx::query_as(
        "select status, decided_by::text, grant_expires_at::text, grant_mode from permission_request where id = $1::uuid",
    )
    .bind(&req).fetch_one(&pool).await.unwrap();
    assert_eq!(
        (st.as_str(), by.as_deref(), ge, gm),
        ("denied", Some(f.actor.as_str()), None, None)
    );
    let meta: Value =
        sqlx::query_scalar("select meta->'permissionRequest' from message where id = $1::uuid")
            .bind(&card)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(meta["status"], "denied");
    assert_eq!(meta["decidedBy"], json!(f.actor));
    assert_eq!(meta["decidedByOwner"], json!(false));
    assert_eq!(
        meta["decidedVia"],
        json!({"kind": "bundle", "bundleMessageId": card})
    );
    assert!(meta["decidedAt"].as_str().unwrap().ends_with('Z'));
    let detail: Value = sqlx::query_scalar(
        "select detail from audit_log where action = 'permission.denied' and detail->>'requestId' = $1",
    )
    .bind(&req).fetch_one(&pool).await.unwrap();
    assert_eq!(
        detail,
        json!({"requestId": req, "kind": "tool", "target": "Bash(x)", "channelId": f.channel,
               "asOwner": false, "via": "bundle", "bundleMessageId": card})
    );
    // 다시 → already_decided.
    let out = decide_deny(
        &pool,
        DenyArgs {
            agent_id: &f.agent,
            request_id: &req,
            actor_id: &f.owner,
            bundle_message_id: None,
            mirror_message_id: None,
            chat: None,
        },
    )
    .await
    .unwrap();
    assert!(
        matches!(
            out,
            DenyOutcome::Refused {
                code: "already_decided",
                ..
            }
        ),
        "{out:?}"
    );
}

/// P1 — 끝난 상태마다 거절 답이 하나다. 만료 sweep 이 먼저 `expired` 로 닫은 요청은 `already_decided` 가 아니라
/// `request_expired`, 대체된 요청은 `superseded`. 어느 쪽도 요청 줄을 고치지 않는다.
#[tokio::test]
async fn deny_on_terminal_state_answers_by_state() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    for (status, want) in [
        ("expired", "request_expired"),
        ("superseded", "superseded"),
        ("obsolete", "pr_closed"),
        ("denied", "already_decided"),
        ("granted", "already_decided"),
        ("approved_once", "already_decided"),
    ] {
        let f = fixture(&pool, "list").await;
        let (req, _card) = request_with_card(&pool, &f).await;
        // sweep·대체·다른 결정이 먼저 이긴 뒤의 줄.
        sqlx::query(
            "update permission_request set status = $2, decided_at = now() where id = $1::uuid",
        )
        .bind(&req)
        .bind(status)
        .execute(&pool)
        .await
        .unwrap();
        let out = decide_deny(
            &pool,
            DenyArgs {
                agent_id: &f.agent,
                request_id: &req,
                actor_id: &f.owner,
                bundle_message_id: None,
                mirror_message_id: None,
                chat: None,
            },
        )
        .await
        .unwrap();
        match out {
            DenyOutcome::Refused {
                status: 409, code, ..
            } => assert_eq!(code, want, "{status}"),
            o => panic!("{status}: {o:?}"),
        }
        let st: String =
            sqlx::query_scalar("select status from permission_request where id = $1::uuid")
                .bind(&req)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(st, status, "거절은 줄을 고치지 않는다");
    }
}

/// P3 B2 — 위임장이 붙은 요청의 거절도 Rust 가 끝낸다(TS 로 넘기지 않음). 위임장·그 줄·활동 시각은 그대로다(TS 거절과 같음).
/// 소유자가 아닌 사람(위임장을 맡기지 않음)과 소유자 둘 다.
#[tokio::test]
async fn deny_with_mandate_leaves_mandate_untouched() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    let f = fixture(&pool, "list").await;
    for actor in [f.actor.clone(), f.owner.clone()] {
        let (req, card) = request_with_card(&pool, &f).await;
        let mandate: String = sqlx::query_scalar(
            "insert into mandate(owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id, last_activity_at) \
             values ($1::uuid, $1::uuid, $2::uuid, $3::uuid, $2::uuid, now() - interval '1 hour') returning id::text",
        )
        .bind(&f.owner)
        .bind(&card)
        .bind(&f.channel)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "insert into mandate_line(mandate_id, cap, scope, granted_by, via) values ($1::uuid, 'tool', 'Bash(git status)', $2::uuid, 'button')",
        )
        .bind(&mandate)
        .bind(&f.owner)
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("update permission_request set mandate_id = $2::uuid where id = $1::uuid")
            .bind(&req)
            .bind(&mandate)
            .execute(&pool)
            .await
            .unwrap();
        let snap = |m: String| {
            let pool = pool.clone();
            async move {
                sqlx::query_as::<_, (i64, String)>(
                    "select (select count(*) from mandate_line where mandate_id = $1::uuid), \
                            (select last_activity_at::text from mandate where id = $1::uuid)",
                )
                .bind(m)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        let before = snap(mandate.clone()).await;
        let out = decide_deny(
            &pool,
            DenyArgs {
                agent_id: &f.agent,
                request_id: &req,
                actor_id: &actor,
                bundle_message_id: None,
                mirror_message_id: None,
                chat: None,
            },
        )
        .await
        .unwrap();
        assert_eq!(
            out,
            DenyOutcome::Denied {
                card_message_id: Some(card.clone()),
                as_owner: actor == f.owner,
            },
            "actor {actor}"
        );
        let st: String =
            sqlx::query_scalar("select status from permission_request where id = $1::uuid")
                .bind(&req)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(st, "denied");
        assert_eq!(snap(mandate.clone()).await, before, "mandate touched");
        let mid: Option<String> = sqlx::query_scalar(
            "select mandate_id::text from permission_request where id = $1::uuid",
        )
        .bind(&req)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(mid.as_deref(), Some(mandate.as_str()));
    }
}

/// 감사 INSERT 가 실패하면 요청 줄·카드 글도 되돌린다(한 tx).
#[tokio::test]
async fn deny_audit_failure_rolls_back_all() {
    let Some(url) = db_url() else { return };
    // 아래 `alter table audit_log` 가 `deny_pool_needs_both_layers` 의 `grant … on audit_log` 와 같은 카탈로그 줄을 고친다.
    let pool = PgPool::connect(&url).await.unwrap();
    let f = fixture(&pool, "list").await;
    let (req, card) = request_with_card(&pool, &f).await;
    let mut tx = pool.begin().await.unwrap();
    let locked = lock_request(&mut tx, &req).await.unwrap().unwrap();
    // 감사 줄이 들어갈 수 없게 — 이 tx 안에서만 check 제약을 걸어(되돌리면 사라짐) 감사 INSERT 를 실패시킨다.
    sqlx::query("alter table audit_log add constraint dc_block check (action <> 'permission.denied') not valid")
        .execute(&mut *tx).await.unwrap();
    let r = harkroom_server::core::decide_core::deny_write(
        &mut tx,
        &locked,
        DenyArgs {
            agent_id: &f.agent,
            request_id: &req,
            actor_id: &f.owner,
            bundle_message_id: None,
            mirror_message_id: None,
            chat: None,
        },
        true,
    )
    .await;
    assert!(r.is_err(), "{r:?}");
    tx.rollback().await.unwrap();
    let st: String =
        sqlx::query_scalar("select status from permission_request where id = $1::uuid")
            .bind(&req)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(st, "pending");
    let meta: Value =
        sqlx::query_scalar("select meta->'permissionRequest' from message where id = $1::uuid")
            .bind(&card)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(meta, json!({}));
}

/// 두 겹 검사: 표·칸 권한이 다 있어도 잠금 함수 EXECUTE 가 없으면 `None`, 주면 `Some`. 칸 권한이 빠져도 `None`.
#[tokio::test]
async fn deny_pool_needs_both_layers() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    let role = format!("dc_dn_{}", tag());
    for q in [
        format!("create role {role} login password '{role}' nosuperuser"),
        format!("grant pg_read_all_data to {role}"),
        format!(
            "grant update (status, decided_at, decided_by, grant_expires_at) on permission_request to {role}"
        ),
        format!("grant update (meta) on message to {role}"),
        format!("grant insert on audit_log to {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&pool)
            .await
            .unwrap();
    }
    let mut u = url::Url::parse(&url).unwrap();
    u.set_username(&role).unwrap();
    u.set_password(Some(&role)).unwrap();
    let w = PgPool::connect(u.as_str()).await.unwrap();
    // grant_mode 칸 없음 → None.
    assert!(deny_pool(&w).await.is_none());
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "grant update (grant_mode) on permission_request to {role}"
    )))
    .execute(&pool)
    .await
    .unwrap();
    // 표·칸 다 있음, EXECUTE 없음 → None.
    assert!(deny_pool(&w).await.is_none());
    let grant =
        format!("grant execute on function permission_decide_lock(uuid, uuid, uuid) to {role}");
    sqlx::query(sqlx::AssertSqlSafe(grant))
        .execute(&pool)
        .await
        .unwrap();
    assert!(deny_pool(&w).await.is_some());
    w.close().await;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "revoke execute on function permission_decide_lock(uuid, uuid, uuid) from {role}"
    )))
    .execute(&pool)
    .await
    .unwrap();
}

/// 옛 TS `permissionCard` 의 쓰기 없는 거부 둘(TS 없이 Rust 단언): ① command 요청은 위임장으로 승인되지 않는다 —
/// `approve_mandate`·`approve_new_mandate` 모두 409 `bad_decision` ② 위임장을 세울 수 없는 merge 는 7일 승인으로 넘어가지 않는다 —
/// `approve_mandate`·`approve_new_mandate` 모두 409 `mandate_unavailable`. 어느 쪽도 요청은 pending 그대로, grant 0.
#[tokio::test]
async fn approve_refusals_write_nothing() {
    use harkroom_server::core::decide_approve::{
        ApproveArgs, ApproveOutcome, check_mandate_core, decide_approve,
    };
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    // 위임장 쓰기 칸 판정(관리자 URL 이라 다 있다) — 꺼져 있으면 approve_new_mandate 가 TS 로 넘어가 이 시험이 보는 답이 아니다.
    assert!(check_mandate_core(&pool).await, "mandate core off");
    let f = fixture(&pool, "list").await;
    sqlx::query("insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)")
        .bind(&f.channel)
        .bind(&f.owner)
        .execute(&pool)
        .await
        .unwrap();
    // 카드 없고 스레드 머리 글도 없는 요청(thread_root_id 는 not null 이라 없는 글의 id 를 넣는다) — 위임장을 세울 머리 글이 없다.
    let request = |kind: &'static str, target: &'static str| {
        let pool = pool.clone();
        let agent = f.agent.clone();
        let channel = f.channel.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at) \
                 values ($1::uuid, $2, $3, 'r', $4::uuid, gen_random_uuid(), now() + interval '1 hour') returning id::text",
            )
            .bind(agent)
            .bind(kind)
            .bind(target)
            .bind(channel)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let status = |req: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "select status from permission_request where id = $1::uuid",
            )
            .bind(req)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let approve = |req: String, option: &'static str| {
        let pool = pool.clone();
        let agent = f.agent.clone();
        let owner = f.owner.clone();
        async move {
            decide_approve(
                &pool,
                ApproveArgs {
                    agent_id: &agent,
                    request_id: &req,
                    actor_id: &owner,
                    option,
                    has_once: false,
                    once: None,
                    bundle_message_id: None,
                    mirror_message_id: None,
                    chat: None,
                },
            )
            .await
            .unwrap()
        }
    };

    let cmd = request("command", "kubectl --context ops get pods").await;
    for option in ["approve_mandate", "approve_new_mandate"] {
        let out = approve(cmd.clone(), option).await;
        assert!(
            matches!(
                out,
                ApproveOutcome::Refused {
                    status: 409,
                    code: "bad_decision",
                    ..
                }
            ),
            "command {option}: {out:?}"
        );
        assert_eq!(status(cmd.clone()).await, "pending", "command {option}");
    }
    let grants: i64 =
        sqlx::query_scalar("select count(*) from command_grant where agent_id = $1::uuid")
            .bind(&f.agent)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(grants, 0, "command: 거부된 승인이 command_grant 를 남겼다");

    let merge = request("merge", "acme-org/no-mandate").await;
    for option in ["approve_mandate", "approve_new_mandate"] {
        let out = approve(merge.clone(), option).await;
        assert!(
            matches!(
                out,
                ApproveOutcome::Refused {
                    status: 409,
                    code: "mandate_unavailable",
                    ..
                }
            ),
            "merge {option}: {out:?}"
        );
        assert_eq!(status(merge.clone()).await, "pending", "merge {option}");
    }
    let grants: i64 = sqlx::query_scalar(
        "select count(*) from account_grant where account_id = $1::uuid and capability = 'repo.merge'",
    )
    .bind(&f.agent)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(grants, 0, "merge: 위임장 없이 7일 grant 를 남겼다");
    let mandates: i64 = sqlx::query_scalar(
        "select count(*) from permission_request where id = $1::uuid and mandate_id is not null",
    )
    .bind(&merge)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(mandates, 0, "merge: 위임장 키가 적혔다");
}

/// 227(머리 글 유일 조건 넓히기 둘째 단계): 133 제약 `mandate_root_message_id_key` 가 빠지고 부분 unique `mandate_root_live_uidx` 만
/// 남은 뒤에도 위임장 insert 골든 세 문장(`… on conflict (root_message_id) where ended_at is null …`)이 돈다. 살아 있는 행과는 부딪혀
/// 행이 하나로 남고, 끝난 행만 있는 머리에는 **새 행이 선다**(S2 B). 223 이전 꼴(조건 없는 `on conflict (root_message_id)`)은 더는
/// 돌지 않는다 — 그래서 227 뒤에는 223 이전 판으로 되돌리지 않는다(마이그레이션 머리 주석).
#[tokio::test]
async fn mandate_root_conflict_after_unique_dropped() {
    let Some(url) = db_url() else { return };
    let pool = PgPool::connect(&url).await.unwrap();
    let f = fixture(&pool, "list").await;
    let golden: Value = serde_json::from_str(include_str!("../golden/sql_fragments.json")).unwrap();
    let idx: Vec<String> = sqlx::query_scalar(
        "select indexname::text from pg_indexes where tablename = 'mandate' \
           and indexname in ('mandate_root_live_uidx', 'mandate_root_message_id_idx', 'mandate_root_message_id_key') order by 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        idx,
        ["mandate_root_live_uidx", "mandate_root_message_id_idx"]
    );
    let new_root = || {
        let (pool, channel, owner) = (pool.clone(), f.channel.clone(), f.owner.clone());
        async move {
            sqlx::query_scalar::<_, String>(
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, '@a go', 'user') returning id::text",
        )
        .bind(channel)
        .bind(owner)
        .fetch_one(&pool)
        .await
        .unwrap()
        }
    };
    let count = |root: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "select count(*) from mandate where root_message_id = $1::uuid",
            )
            .bind(&root)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    for key in [
        "card_thread_insert",
        "mandate_root_insert",
        "mandate_keyless_insert",
    ] {
        let sql = golden[key].as_str().unwrap().to_string();
        assert!(
            sql.contains("on conflict (root_message_id) where ended_at is null do"),
            "{key}"
        );
        let run = |root: String, at: &'static str| {
            let pool = pool.clone();
            let sql = sql.clone();
            let owner = f.owner.clone();
            let channel = f.channel.clone();
            async move {
                let mut q = sqlx::query(sqlx::AssertSqlSafe(sql))
                    .bind(owner.clone())
                    .bind(root)
                    .bind(channel)
                    .bind(at);
                if key != "mandate_keyless_insert" {
                    q = q.bind(owner);
                }
                q.fetch_all(&pool).await
            }
        };
        let root = new_root().await;
        // 처음은 새로 넣고, 같은 머리로 다시 하면 살아 있는 행과 부딪혀(update·nothing) 행은 하나뿐이다.
        for round in 0..2 {
            let r = run(root.clone(), "2026-12-04T00:00:00Z").await;
            assert!(r.is_ok(), "{key} round {round}: {r:?}");
        }
        assert_eq!(count(root.clone()).await, 1, "{key}");
        // 끝난 행만 있는 머리: 이제 끝난 행과 부딪히지 않고 새 살아 있는 행이 선다.
        sqlx::query("update mandate set ended_at = now() where root_message_id = $1::uuid")
            .bind(&root)
            .execute(&pool)
            .await
            .unwrap();
        let rows = run(root.clone(), "2026-12-04T00:01:00Z").await;
        assert!(rows.is_ok(), "{key} ended: {rows:?}");
        let rows = rows.unwrap();
        assert_eq!(count(root.clone()).await, 2, "{key} ended → 새 행");
        assert_eq!(rows.len(), 1, "{key} ended");
        if key == "card_thread_insert" {
            use sqlx::Row as _;
            assert!(!rows[0].get::<bool, _>("ended"), "{key} ended flag");
            assert!(rows[0].get::<bool, _>("inserted"), "{key} inserted");
        }
        // 223 이전 꼴은 제약이 없어 PG 가 충돌 대상을 찾지 못한다(42P10).
        let old = sql.replace(" where ended_at is null do", " do");
        let mut q = sqlx::query(sqlx::AssertSqlSafe(old))
            .bind(&f.owner)
            .bind(new_root().await)
            .bind(&f.channel)
            .bind("2026-12-04T00:02:00Z");
        if key != "mandate_keyless_insert" {
            q = q.bind(&f.owner);
        }
        let err = q.fetch_all(&pool).await.expect_err("223 이전 꼴");
        assert_eq!(
            err.as_database_error().and_then(|e| e.code()).as_deref(),
            Some("42P10"),
            "{key} old form"
        );
    }
}
