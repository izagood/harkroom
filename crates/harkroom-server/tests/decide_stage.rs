//! 단계별로 승인 카드를 정하는 규칙(`core::decide_stage`, 스위치 `HARKROOM_DECIDE_STAGE`)을 실제 스키마에서 본다: 표의 칸마다 되는 경우와
//! 막히는 경우 · 시킨 사람의 승인은 그 사람의 일에만 · 꺼진 에이전트의 카드는 소유자가 · 모르는 시킨 사람 · 끄면 옛 범위 · 잠금 ·
//! `decide-check` 의 `card` 가 실제로 누른 결과와 같은가.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
mod common;

use harkroom_server::core::decide_approve::{ApproveArgs, ApproveOutcome, decide_approve};
use harkroom_server::core::decide_core::{DenyArgs, DenyOutcome, decide_deny};
use harkroom_server::core::decide_stage::{self as ds, Use};
use harkroom_server::core::readiness::Gate;
use harkroom_server::core::{grant_key, switches, use_grant_revoke};
use serde_json::{Value, json};
use sqlx::PgPool;

const RULE: &str = "Bash(git status:*)";

struct Env {
    pool: PgPool,
    alice: String,
    bob: String,
    carl: String,
    agent: String,
    ch: String,
    op: String,
}

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn exec(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

async fn env() -> Option<Env> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let alice = one(&pool, HUMAN, &["ds_alice"]).await;
    let bob = one(&pool, HUMAN, &["ds_bob"]).await;
    let carl = one(&pool, HUMAN, &["ds_carl"]).await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('ds_agent', 'a', 'agent') returning id::text",
        &[],
    )
    .await;
    exec(
        &pool,
        "insert into agent_config(account_id, owner_account_id, invoke_scope) values ($1::uuid, $2::uuid, 'community')",
        &[&agent, &alice],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('ds-c', 'standard') returning id::text",
        &[],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'ds-op', 'ds-h') returning id::text",
        &[&alice],
    )
    .await;
    assert_eq!(ds::check(&pool, &pool).await.unwrap(), Vec::<String>::new());
    let e = Env {
        pool,
        alice,
        bob,
        carl,
        agent,
        ch,
        op,
    };
    e.switch("on").await;
    Some(e)
}

impl Env {
    async fn switch(&self, v: &str) {
        exec(
            &self.pool,
            "insert into switch_value (key, scope, value) values ('HARKROOM_DECIDE_STAGE', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
            &[v],
        )
        .await;
        switches::reload(&self.pool).await.unwrap();
    }

    async fn stage(&self, who: &str, stage: i16) {
        sqlx::query(
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage) values ($1::uuid, 'person', $2::uuid, $3) \
             on conflict (agent_id, subject_kind, subject_id, channel_id) where revoked_at is null do update set stage = excluded.stage",
        )
        .bind(&self.agent)
        .bind(who)
        .bind(stage)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn message(&self) -> String {
        one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&self.ch, &self.agent],
        )
        .await
    }

    /// `asker` 가 시킨 일에서 세운 카드의 요청. 비면 일이 안 적힌 카드다.
    async fn request(&self, kind: &str, asker: &str) -> String {
        let card = self.message().await;
        if !asker.is_empty() {
            exec(
                &self.pool,
                "with w as (insert into auth_work(id, root_id, requester_account_id, source_message_id, channel_id, thread_root_id, assignee_account_id) \
                    select g, g, $2::uuid, gen_random_uuid(), $3::uuid, gen_random_uuid(), $4::uuid from gen_random_uuid() g returning id) \
                 insert into auth_work_card(message_id, auth_work_id) select $1::uuid, id from w",
                &[&card, asker, &self.ch, &self.agent],
            )
            .await;
        }
        let target = if kind == "tool" { RULE } else { "git status" };
        one(
            &self.pool,
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, card_message_id, expires_at) \
             values ($1::uuid, $2, $3, 'r', $4::uuid, gen_random_uuid(), $5::uuid, now() + interval '1 hour') returning id::text",
            &[&self.agent, kind, target, &self.ch, &card],
        )
        .await
    }

    /// 정할 수 있나 — 403 이 아니면 판정은 지난 것이다(소유자가 아닌 승인의 쓰기 칸은 이 시험이 보지 않는다).
    async fn may(&self, actor: &str, kind: &str, option: &str, asker: &str) -> bool {
        let req = self.request(kind, asker).await;
        let out = decide_approve(
            &self.pool,
            ApproveArgs {
                agent_id: &self.agent,
                request_id: &req,
                actor_id: actor,
                option,
                has_once: false,
                once: None,
                bundle_message_id: None,
                mirror_message_id: None,
                chat: None,
            },
        )
        .await
        .unwrap();
        !matches!(out, ApproveOutcome::Refused { status: 403, .. })
    }

    async fn may_deny(&self, actor: &str, asker: &str) -> bool {
        let req = self.request("tool", asker).await;
        let out = decide_deny(
            &self.pool,
            DenyArgs {
                agent_id: &self.agent,
                request_id: &req,
                actor_id: actor,
                bundle_message_id: None,
                mirror_message_id: None,
                chat: None,
            },
        )
        .await
        .unwrap();
        !matches!(out, DenyOutcome::Refused { status: 403, .. })
    }

    /// `principal` 이 시킨 턴의 임대. 비면 모름.
    async fn lease(&self, principal: &str) -> String {
        let m = self.message().await;
        one(
            &self.pool,
            "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, principal_account_id) \
             values (md5(random()::text), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, now() + interval '1 hour', nullif($5, '')::uuid) returning id::text",
            &[&self.agent, &self.op, &m, &self.ch, principal],
        )
        .await
    }

    /// `by` 가 준 명령 승인이 `principal` 의 턴에서 통하나. 쓰지 않고 되돌린다.
    async fn command_works(&self, by: &str, single: bool, principal: &str) -> bool {
        self.command_works_in(Gate::Open, by, single, principal)
            .await
    }

    async fn command_works_in(&self, gate: Gate, by: &str, single: bool, principal: &str) -> bool {
        let lease = self.lease(principal).await;
        let thread = self.message().await;
        sqlx::query(
            "insert into command_grant(agent_id, channel_id, thread_root_id, command, single_use, expires_at, granted_by) \
             values ($1::uuid, $2::uuid, $3::uuid, 'git status', $4, now() + interval '1 hour', $5::uuid)",
        )
        .bind(&self.agent)
        .bind(&self.ch)
        .bind(&thread)
        .bind(single)
        .bind(by)
        .execute(&self.pool)
        .await
        .unwrap();
        let find: &'static str = Box::leak(
            format!(
                "with t as ({}) select t.id::text from t",
                ds::pick_in(gate, fragment("grant_match_command").leak(), Use::Command)
            )
            .into_boxed_str(),
        );
        let hit: Option<String> = sqlx::query_scalar(find)
            .bind(&self.agent)
            .bind(&self.ch)
            .bind(&thread)
            .bind("git status")
            .bind(one(&self.pool, "select now()::text", &[]).await)
            .bind("[]")
            .bind("/w")
            .bind(&lease)
            .bind(Vec::<String>::new())
            .fetch_optional(&self.pool)
            .await
            .unwrap();
        hit.is_some()
    }

    /// `by` 가 `principal` 에게 묶어 준 7일 도구 허가를 `turn` 이 시킨 턴이 읽나.
    async fn tool_works(&self, by: &str, principal: &str, turn: &str, how: Use) -> bool {
        exec(
            &self.pool,
            "delete from account_grant where account_id = $1::uuid",
            &[&self.agent],
        )
        .await;
        let scope = format!("tool:{}:{RULE}", self.ch);
        exec(
            &self.pool,
            "insert into account_grant(account_id, capability, scope, granted_by, expires_at, principal_id) \
             values ($1::uuid, 'tool.allow', $2, $3::uuid, now() + interval '7 days', $4::uuid)",
            &[&self.agent, &scope, by, principal],
        )
        .await;
        let base = fragment("grant_tool_allows");
        let sql = if how == Use::Principal {
            ds::swap(&grant_key::matching(&base, 5), how)
        } else {
            ds::swap(&base, how)
        };
        let sql: &'static str = Box::leak(sql.into_boxed_str());
        let mut q = sqlx::query_scalar::<_, String>(sql)
            .bind(&self.agent)
            .bind(format!("tool:{}:", self.ch))
            .bind(one(&self.pool, "select now()::text", &[]).await)
            .bind(&self.ch);
        if how == Use::Principal {
            q = q.bind(turn.to_owned());
        }
        !q.fetch_all(&self.pool).await.unwrap().is_empty()
    }
}

fn fragment(k: &str) -> String {
    let v: serde_json::Value =
        serde_json::from_str(include_str!("../golden/sql_fragments.json")).unwrap();
    v[k].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn each_stage_decides_what_the_table_says() {
    let Some(e) = env().await else { return };
    for (stage, once, week) in [(1, false, false), (2, true, false), (3, true, true)] {
        e.stage(&e.bob, stage).await;
        e.stage(&e.carl, 3).await;
        for (kind, option, want) in [
            ("command", "approve_once", once),
            ("command", "approve_hour", week),
            ("tool", "approve", week),
        ] {
            let at = format!("stage {stage} {option}");
            assert!(e.may(&e.alice, kind, option, &e.bob).await, "owner {at}");
            assert_eq!(
                e.may(&e.bob, kind, option, &e.bob).await,
                want,
                "asker {at}"
            );
            // 단계가 높아도 시킨 사람이 아니면, 또 소유자가 시킨 일이면 정하지 못한다.
            assert!(!e.may(&e.carl, kind, option, &e.bob).await, "other {at}");
            assert!(
                !e.may(&e.bob, kind, option, &e.alice).await,
                "owner's work {at}"
            );
            // 누가 시켰는지 모르면 소유자만.
            assert!(!e.may(&e.bob, kind, option, "").await, "unknown {at}");
            assert!(
                e.may(&e.alice, kind, option, "").await,
                "owner unknown {at}"
            );
        }
        assert!(e.may_deny(&e.alice, &e.bob).await);
        assert_eq!(e.may_deny(&e.bob, &e.bob).await, once, "deny {stage}");
        assert!(!e.may_deny(&e.carl, &e.bob).await);
    }
}

#[tokio::test]
async fn an_old_range_is_stage_one_and_off_keeps_the_old_answer() {
    let Some(e) = env().await else { return };
    assert!(!e.may(&e.bob, "tool", "approve", &e.bob).await);
    assert!(!e.may(&e.bob, "command", "approve_once", &e.bob).await);
    e.switch("off").await;
    assert!(e.may(&e.bob, "tool", "approve", &e.bob).await);
    assert!(e.may(&e.carl, "tool", "approve", &e.bob).await);
}

/// 켜졌지만 권한 확인이 끝나지 않았으면 단계가 있어도 소유자만 정하고, 소유자가 준 명령 승인만 통한다.
#[tokio::test]
async fn only_the_owner_decides_until_the_check_passes() {
    let Some(e) = env().await else { return };
    e.stage(&e.bob, 3).await;
    let role = format!("ds_none_{}", std::process::id());
    for q in [
        format!("create role {role} login password 'x'"),
        format!("grant usage on schema public to {role}"),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&e.pool)
            .await
            .unwrap();
    }
    let opts = e.pool.connect_options().as_ref().clone();
    let none = PgPool::connect_with(opts.username(&role).password("x"))
        .await
        .unwrap();
    for (switch, passes, bobs, gate) in [
        ("off", false, true, Gate::Off),
        ("on", false, false, Gate::Waiting),
        ("on", true, true, Gate::Open),
    ] {
        let read = if passes { &e.pool } else { &none };
        assert_eq!(ds::check(read, &e.pool).await.unwrap().is_empty(), passes);
        e.switch(switch).await;
        assert_eq!(ds::gate(&e.agent), gate);
        for option in ["approve_once", "approve"] {
            let kind = if option == "approve" {
                "tool"
            } else {
                "command"
            };
            assert_eq!(e.may(&e.bob, kind, option, &e.bob).await, bobs, "{gate:?}");
            assert!(e.may(&e.alice, kind, option, &e.bob).await, "{gate:?}");
        }
        assert_eq!(e.may_deny(&e.bob, &e.bob).await, bobs, "{gate:?}");
        assert!(e.may_deny(&e.alice, &e.bob).await, "{gate:?}");
        for single in [true, false] {
            assert_eq!(
                e.command_works_in(gate, &e.bob, single, &e.bob).await,
                bobs,
                "{gate:?}"
            );
            assert!(e.command_works_in(gate, &e.alice, single, &e.bob).await);
        }
    }
    none.close().await;
    for q in [format!("drop owned by {role}"), format!("drop role {role}")] {
        sqlx::query(sqlx::AssertSqlSafe(q))
            .execute(&e.pool)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn the_owner_decides_for_a_disabled_agent() {
    let Some(e) = env().await else { return };
    e.stage(&e.bob, 3).await;
    exec(
        &e.pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[&e.agent],
    )
    .await;
    assert!(e.may(&e.alice, "tool", "approve", &e.bob).await);
    assert!(!e.may(&e.bob, "command", "approve_once", &e.bob).await);
    assert!(e.command_works(&e.alice, true, &e.bob).await);
    assert!(!e.command_works(&e.bob, true, &e.bob).await);
}

#[tokio::test]
async fn an_askers_approval_works_only_for_their_own_work() {
    let Some(e) = env().await else { return };
    for (stage, once, hour) in [(1, false, false), (2, true, false), (3, true, true)] {
        e.stage(&e.bob, stage).await;
        for (single, want) in [(true, once), (false, hour)] {
            assert_eq!(
                e.command_works(&e.bob, single, &e.bob).await,
                want,
                "stage {stage} single {single}"
            );
            assert!(!e.command_works(&e.bob, single, &e.alice).await);
            assert!(!e.command_works(&e.bob, single, "").await);
            for turn in [&e.alice, &e.bob] {
                assert!(e.command_works(&e.alice, single, turn).await);
            }
        }
        assert_eq!(
            e.tool_works(&e.bob, &e.bob, &e.bob, Use::Principal).await,
            stage == 3
        );
        assert!(!e.tool_works(&e.bob, &e.bob, &e.alice, Use::Principal).await);
        // 다른 사람에게 묶인 줄, 시킨 사람별로 가르지 않는 읽기.
        assert!(
            !e.tool_works(&e.bob, &e.alice, &e.alice, Use::Principal)
                .await
        );
        assert!(!e.tool_works(&e.bob, &e.bob, "", Use::OwnerOnly).await);
        assert!(e.tool_works(&e.alice, &e.bob, &e.bob, Use::Principal).await);
        assert!(e.tool_works(&e.alice, &e.alice, "", Use::OwnerOnly).await);
    }
}

#[tokio::test]
async fn a_merge_approval_works_only_for_the_approvers_work() {
    let Some(e) = env().await else { return };
    // 운영 문장과 같은 꼴 — 조건 꼬리가 달라지면 `approval_sql` 이 panic 한다.
    const FIND: &str = "select id::text from merge_approval \
         where agent_id = $1::uuid and scope = $2 and pr_number = $3 and head_sha = $4 \
           and channel_id = $5::uuid and thread_root_id = $6::uuid and used_at is null and expires_at > $7::timestamptz \
           and (not ci_override or $8::boolean) \
         order by approved_at desc limit 1";
    for stage in 1..=3 {
        e.stage(&e.bob, stage).await;
        for (by, turn, want) in [
            (&e.bob, e.bob.as_str(), stage >= 2),
            (&e.bob, e.alice.as_str(), false),
            (&e.bob, "", false),
            (&e.alice, e.alice.as_str(), true),
            (&e.alice, e.bob.as_str(), true),
        ] {
            let thread = e.message().await;
            let lease = e.lease(turn).await;
            exec(
                &e.pool,
                "with d as (insert into merge_denial(agent_id, scope, pr_number, head_sha, channel_id, thread_root_id, lease_id, expires_at) \
                     values ($1::uuid, 'repo:a/b', 7, 'h', $2::uuid, $3::uuid, gen_random_uuid(), now() + interval '1 hour') returning id) \
                 insert into merge_approval(denial_id, agent_id, scope, pr_number, head_sha, gh_user, channel_id, thread_root_id, approved_by, expires_at) \
                 select d.id, $1::uuid, 'repo:a/b', 7, 'h', 'g', $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour' from d",
                &[&e.agent, &e.ch, &thread, by],
            )
            .await;
            let hit: Option<String> = sqlx::query_scalar(ds::approval_sql(Gate::Open, FIND))
                .bind(&e.agent)
                .bind("repo:a/b")
                .bind(7_i64)
                .bind("h")
                .bind(&e.ch)
                .bind(&thread)
                .bind(one(&e.pool, "select now()::text", &[]).await)
                .bind(true)
                .bind(&lease)
                .fetch_optional(&e.pool)
                .await
                .unwrap();
            assert_eq!(hit.is_some(), want, "stage {stage}");
        }
    }
}

#[tokio::test]
async fn deciding_waits_for_a_change_to_the_stages() {
    let Some(e) = env().await else { return };
    e.stage(&e.bob, 3).await;
    // 정하는 쪽끼리는 서로 막지 않는다.
    let mut a = e.pool.begin().await.unwrap();
    ds::lock_shared(&mut a).await.unwrap();
    assert!(e.may(&e.bob, "tool", "approve", &e.bob).await);
    a.rollback().await.unwrap();
    // 허용 줄을 고치는 중이면 끝나기를 기다렸다가 고친 뒤의 단계로 정한다.
    let mut w = e.pool.begin().await.unwrap();
    use_grant_revoke::lock(&mut w).await.unwrap();
    sqlx::query("update agent_use_grant set stage = 1 where agent_id = $1::uuid")
        .bind(&e.agent)
        .execute(&mut *w)
        .await
        .unwrap();
    let (ok, _) = tokio::join!(e.may(&e.bob, "tool", "approve", &e.bob), async {
        common::someone_waits(&e.pool).await;
        w.commit().await.unwrap();
    });
    assert!(!ok);
}

/// 명령마다 도는 문장의 속도 — 재기만 한다(`--ignored`). 옛 판정과 새 판정을 번갈아 돌리고 되돌린다.
#[tokio::test]
#[ignore]
async fn measure_grant_match_command() {
    let Some(e) = env().await else { return };
    e.stage(&e.bob, 3).await;
    let old: &'static str = Box::leak(
        format!(
            "with t as ({}) select t.id::text from t",
            fragment("grant_match_command")
        )
        .into_boxed_str(),
    );
    let new: &'static str = Box::leak(ds::swap(old, Use::Command).into_boxed_str());
    for by in [&e.alice, &e.bob] {
        assert!(e.command_works(by, false, &e.bob).await);
        let thread = one(
            &e.pool,
            "select thread_root_id::text from command_grant where granted_by = $1::uuid",
            &[by],
        )
        .await;
        let lease = e.lease(&e.bob).await;
        let now = one(&e.pool, "select now()::text", &[]).await;
        let mut took = [Vec::new(), Vec::new()];
        for _ in 0..100 {
            for (i, sql) in [old, new].into_iter().enumerate() {
                let mut tx = e.pool.begin().await.unwrap();
                let t = std::time::Instant::now();
                let hit: Option<String> = sqlx::query_scalar(sql)
                    .bind(&e.agent)
                    .bind(&e.ch)
                    .bind(&thread)
                    .bind("git status")
                    .bind(&now)
                    .bind("[]")
                    .bind("/w")
                    .bind(&lease)
                    .bind(Vec::<String>::new())
                    .fetch_optional(&mut *tx)
                    .await
                    .unwrap();
                took[i].push(t.elapsed().as_micros());
                assert!(hit.is_some());
                tx.rollback().await.unwrap();
            }
        }
        for (name, v) in ["old", "new"].into_iter().zip(&mut took) {
            v.sort();
            let who = if by == &e.alice { "owner" } else { "asker" };
            println!("{who} {name}: p50 {}us p95 {}us", v[50], v[95]);
        }
    }
}

// ───────────────────────── `GET /agents/{id}/decide-check` 의 `card` ─────────────────────────

const TOOL_CARD: &[&str] = &[
    "approve_mandate",
    "approve_new_mandate",
    "approve_turn",
    "approve",
    "deny",
];
const COMMAND_CARD: &[&str] = &[
    "approve_once",
    "approve_turn",
    "approve_hour",
    "approve_exact_7d",
    "deny",
];

impl Env {
    /// 승인의 쓰는 칸까지 다 켠 서버 — 단추를 누르면 실제로 승인된다.
    async fn ready(&self) -> String {
        use harkroom_server::core::{decide_approve, decide_check, decide_owner_notice};
        assert!(decide_approve::check_mandate_core(&self.pool).await);
        decide_owner_notice::set_owner_notice_core(true);
        for who in [&self.alice, &self.bob, &self.carl] {
            exec(
                &self.pool,
                "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
                &[&harkroom_server::auth::hash_token(who), who],
            )
            .await;
        }
        let r = decide_check::routes(
            self.pool.clone(),
            harkroom_server::auth::AuthPools {
                read: self.pool.clone(),
                write: Some(self.pool.clone()),
            },
            std::sync::Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        format!("http://{}", common::serve(r.router).await)
    }

    async fn ask(&self, base: &str, who: &str, agent: &str, ch: &str, request: &str) -> Value {
        let request = if request.is_empty() {
            String::new()
        } else {
            format!("&requestId={request}")
        };
        let (s, _, b) = common::send(
            base,
            axum::http::Method::GET,
            &format!("/agents/{agent}/decide-check?channelId={ch}{request}"),
            &[("authorization", &format!("Bearer {who}"))],
            "",
        )
        .await;
        assert_eq!(s.as_u16(), 200, "{b}");
        serde_json::from_str(&b).unwrap()
    }

    async fn card(&self, base: &str, who: &str, request: &str) -> Value {
        self.ask(base, who, &self.agent, &self.ch, request).await["card"].clone()
    }

    /// 선택지가 실린 카드. `root` 는 카드가 선 스레드의 머리를 쓴 사람이다.
    async fn card_request(
        &self,
        kind: &str,
        asker: &str,
        options: &[&str],
        root: &str,
        mandate: bool,
    ) -> String {
        // `exact` 는 그대로 7일을 줄 수 있는 명령이다.
        let (kind, command) = if kind == "exact" {
            ("command", "git status")
        } else {
            (kind, "kubectl --kubeconfig /k/config --context c1 get pods")
        };
        let req = self.request(kind, asker).await;
        let meta = json!({
            "ask": { "options": options.iter().map(|o| json!({ "id": o, "label": o })).collect::<Vec<_>>() },
            "permissionRequest": { "requestId": req },
        });
        exec(
            &self.pool,
            "update message set meta = $2::jsonb where id = (select card_message_id from permission_request where id = $1::uuid)",
            &[&req, &meta.to_string()],
        )
        .await;
        let head = one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
            &[&self.ch, root],
        )
        .await;
        exec(
            &self.pool,
            "update permission_request set thread_root_id = $2::uuid, \
                    target = case when kind = 'command' then $3 else target end where id = $1::uuid",
            &[&req, &head, command],
        )
        .await;
        if mandate {
            exec(
                &self.pool,
                "with m as (insert into mandate(owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
                    values ($2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid) returning id) \
                 update permission_request set mandate_id = (select id from m) where id = $1::uuid",
                &[&req, &self.alice, root, &head, &self.ch],
            )
            .await;
        }
        req
    }

    /// 실제로 누른다 — 됐나.
    async fn press(&self, who: &str, request: &str, option: &str) -> bool {
        if option == "deny" {
            let out = decide_deny(
                &self.pool,
                DenyArgs {
                    agent_id: &self.agent,
                    request_id: request,
                    actor_id: who,
                    bundle_message_id: None,
                    mirror_message_id: None,
                    chat: None,
                },
            )
            .await
            .unwrap();
            return matches!(out, DenyOutcome::Denied { .. });
        }
        let out = decide_approve(
            &self.pool,
            ApproveArgs {
                agent_id: &self.agent,
                request_id: request,
                actor_id: who,
                option,
                has_once: false,
                once: None,
                bundle_message_id: None,
                mirror_message_id: None,
                chat: None,
            },
        )
        .await
        .unwrap();
        matches!(out, ApproveOutcome::Granted { .. })
    }
}

/// 카드에 없는 오래 가는 승인은 누구도 못 누르고, `card` 도 그렇게 말한다.
#[tokio::test]
async fn a_card_takes_only_the_lasting_options_it_shows() {
    let Some(e) = env().await else { return };
    let base = e.ready().await;
    exec(
        &e.pool,
        "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', 'on') \
         on conflict (key, scope) do update set value = excluded.value",
        &[],
    )
    .await;
    switches::reload(&e.pool).await.unwrap();
    let turn: &[&str] = &["approve_turn", "deny"];
    let once: &[&str] = &["approve_once", "approve_turn", "deny"];
    let standing: &[&str] = &["approve_mandate", "approve_new_mandate", "approve"];
    for (kind, offered, not) in [
        ("tool", turn, standing),
        ("exact", once, &["approve_exact_7d"][..]),
    ] {
        let req = e
            .card_request(kind, &e.alice, offered, &e.alice, true)
            .await;
        let card = e.card(&base, &e.alice, &req).await;
        assert_eq!(card["options"], json!(offered), "{kind}");
        assert_eq!(card["upTo"], "once", "{kind}");
        for o in not {
            assert!(!e.press(&e.alice, &req, o).await, "{kind} {o}");
        }
        assert!(e.press(&e.alice, &req, "approve_turn").await, "{kind}");
    }
    // 앱마다 보내는 id 가 달라도 카드에 오래 가는 승인이 하나라도 있으면 받는다.
    for o in standing {
        let req = e
            .card_request(
                "tool",
                &e.alice,
                &["approve_mandate", "deny"],
                &e.alice,
                true,
            )
            .await;
        assert!(e.press(&e.alice, &req, o).await, "{o}");
    }
}

/// 단계·시킨 사람·카드·스레드를 바꿔 가며, `options` 에 있는 것만 실제로 눌린다.
async fn options_match_the_press(judge: &str) {
    let Some(e) = env().await else { return };
    let base = e.ready().await;
    exec(
        &e.pool,
        "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', $1) \
         on conflict (key, scope) do update set value = excluded.value",
        &[judge],
    )
    .await;
    switches::reload(&e.pool).await.unwrap();
    let mut pressed = std::collections::BTreeSet::new();
    for stage in 1..=3 {
        e.stage(&e.bob, stage).await;
        for (kind, offered) in [
            ("tool", TOOL_CARD),
            ("command", COMMAND_CARD),
            ("exact", COMMAND_CARD),
        ] {
            for asker in [e.bob.as_str(), e.alice.as_str(), ""] {
                for root in [&e.alice, &e.bob] {
                    for mandate in [false, true] {
                        for who in [&e.alice, &e.bob] {
                            let at = format!(
                                "{judge} stage {stage} {kind} mandate {mandate} root-by-owner {} owner {} asker {}",
                                root == &e.alice,
                                who == &e.alice,
                                if asker == e.bob {
                                    "bob"
                                } else if asker.is_empty() {
                                    "?"
                                } else {
                                    "alice"
                                },
                            );
                            let req = e.card_request(kind, asker, offered, root, mandate).await;
                            let card = e.card(&base, who, &req).await;
                            let shown: Vec<&str> = card["options"]
                                .as_array()
                                .unwrap_or_else(|| panic!("{at}: {card}"))
                                .iter()
                                .map(|o| o.as_str().unwrap())
                                .collect();
                            for o in offered {
                                let fresh =
                                    e.card_request(kind, asker, offered, root, mandate).await;
                                let done = e.press(who, &fresh, o).await;
                                assert_eq!(shown.contains(o), done, "{at} {o}: {card}");
                                if done {
                                    pressed.insert((kind, *o));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    // 아무것도 안 눌려서 같은 것이 아니다.
    for o in [
        "approve",
        "approve_mandate",
        "approve_new_mandate",
        "approve_turn",
        "deny",
    ] {
        assert!(pressed.contains(&("tool", o)), "tool {o}");
    }
    for o in ["approve_once", "approve_hour", "deny"] {
        assert!(pressed.contains(&("command", o)), "command {o}");
    }
    let by_line = judge == "on";
    for o in ["approve_turn", "approve_exact_7d"] {
        assert_eq!(pressed.contains(&("exact", o)), by_line, "command {o}");
    }
}

#[tokio::test]
async fn the_card_offers_what_a_press_does() {
    options_match_the_press("off").await;
}

#[tokio::test]
async fn the_card_offers_what_a_press_does_with_lines() {
    options_match_the_press("on").await;
}

#[tokio::test]
async fn the_card_says_how_far_and_why() {
    let Some(e) = env().await else { return };
    let base = e.ready().await;
    e.stage(&e.carl, 3).await;
    let options = &["approve_once", "approve_hour", "deny"];
    let get = async |who: &str, asker: &str, options: &[&str], kind: &str| {
        let r = e.card_request(kind, asker, options, &e.alice, false).await;
        e.card(&base, who, &r).await
    };
    let none = |why: Value, stage: Value| json!({ "upTo": "none", "options": [], "why": why, "stage": stage });
    // 허용이 없어진 사람은 단계가 없다. 옛 범위로 부르는 사람은 1단계다.
    assert_eq!(
        get(&e.bob, &e.bob, options, "command").await,
        none(json!("stage"), json!(1))
    );
    e.stage(&e.bob, 2).await;
    assert_eq!(
        get(&e.bob, &e.bob, options, "command").await,
        json!({ "upTo": "once", "options": ["approve_once", "deny"], "why": "stage", "stage": 2 })
    );
    // 7일만 있는 카드도 거절은 할 수 있다.
    assert_eq!(
        get(&e.bob, &e.bob, &["approve", "deny"], "tool").await,
        json!({ "upTo": "once", "options": ["deny"], "why": "stage", "stage": 2 })
    );
    e.stage(&e.bob, 3).await;
    assert_eq!(
        get(&e.bob, &e.bob, &["approve", "deny"], "tool").await,
        json!({ "upTo": "week", "options": ["approve", "deny"], "why": null, "stage": 3 })
    );
    // 단계는 묻는 본인의 것이다.
    e.stage(&e.bob, 2).await;
    assert_eq!(
        get(&e.carl, &e.bob, options, "command").await,
        none(json!("not_asker"), json!(3))
    );
    assert_eq!(
        get(&e.bob, &e.carl, options, "command").await,
        none(json!("not_asker"), json!(2))
    );
    assert_eq!(
        get(&e.bob, "", options, "command").await,
        none(json!("asker_unknown"), json!(2))
    );
    assert_eq!(
        get(&e.alice, "", options, "command").await,
        json!({ "upTo": "once", "options": options, "why": null, "stage": null })
    );
    // 소유자가 결정을 나누지 않으면 단계나 시킨 사람 탓이 아니다.
    exec(
        &e.pool,
        "update agent_config set user_decide = false where account_id = $1::uuid",
        &[&e.agent],
    )
    .await;
    assert_eq!(
        get(&e.bob, &e.bob, options, "command").await,
        none(json!(null), json!(2))
    );
    assert_eq!(
        get(&e.bob, &e.carl, options, "command").await["why"],
        json!(null)
    );
    // 끝났거나 시한이 지난 요청에는 누를 것이 없다.
    for sql in [
        "update permission_request set status = 'denied', decided_at = now() where id = $1::uuid",
        "update permission_request set expires_at = now() - interval '1 minute' where id = $1::uuid",
    ] {
        let r = e
            .card_request("command", &e.bob, options, &e.alice, false)
            .await;
        exec(&e.pool, sql, &[&r]).await;
        assert_eq!(
            e.card(&base, &e.alice, &r).await,
            none(json!(null), json!(null))
        );
    }
}

/// 요청을 말하면 안 되는 자리에서는 `requestId` 를 안 준 답과 글자까지 같다. 스위치가 꺼졌을 때도 그렇다.
#[tokio::test]
async fn a_request_that_is_not_yours_to_see_leaves_no_trace() {
    let Some(e) = env().await else { return };
    let base = e.ready().await;
    e.stage(&e.bob, 3).await;
    let req = e
        .card_request("tool", &e.bob, TOOL_CARD, &e.alice, false)
        .await;
    let missing = "00000000-0000-4000-8000-000000000000";
    let other_agent = one(
        &e.pool,
        "with a as (insert into account(handle, display_name, kind) values ('ds_other', 'a', 'agent') returning id) \
         insert into agent_config(account_id, owner_account_id, invoke_scope) select id, $1::uuid, 'community' from a returning account_id::text",
        &[&e.alice],
    )
    .await;
    let other_ch = one(
        &e.pool,
        "insert into channel(name, kind) values ('ds-d', 'standard') returning id::text",
        &[],
    )
    .await;
    let same = async |who: &str, agent: &str, ch: &str, r: &str| {
        let with = e.ask(&base, who, agent, ch, r).await;
        assert_eq!(with, e.ask(&base, who, agent, ch, "").await);
        assert!(with.get("card").is_none());
        with
    };
    assert!(e.card(&base, &e.bob, &req).await.is_object());
    same(&e.bob, &e.agent, &e.ch, missing).await;
    same(&e.bob, &e.agent, &e.ch, "not-a-uuid").await;
    same(&e.bob, &other_agent, &e.ch, &req).await;
    same(&e.bob, &e.agent, &other_ch, &req).await;
    // 소유자여도 카드가 선 채널을 못 보면 같다.
    exec(
        &e.pool,
        "update channel set visibility = 'private' where id = $1::uuid",
        &[&e.ch],
    )
    .await;
    for who in [&e.alice, &e.bob] {
        let hidden = same(who, &e.agent, &e.ch, &req).await;
        assert_eq!(hidden, same(who, &e.agent, &e.ch, missing).await);
    }
    exec(
        &e.pool,
        "update channel set visibility = 'public' where id = $1::uuid",
        &[&e.ch],
    )
    .await;
    // 사람 세션이 아니면 카드를 말하지 않는다(PAT 는 에이전트 것만 인증된다).
    exec(
        &e.pool,
        "insert into pat(account_id, label, token_hash) values ($1::uuid, 'x', $2)",
        &[&e.agent, &harkroom_server::auth::hash_token("ds-pat")],
    )
    .await;
    let pat = e.ask(&base, "ds-pat", &e.agent, &e.ch, &req).await;
    assert!(
        pat.get("card").is_none() && pat["viewerCanDecide"] == false,
        "{pat}"
    );
    e.switch("off").await;
    for who in [&e.alice, &e.bob, &e.carl] {
        let old = same(who, &e.agent, &e.ch, &req).await;
        let keys: Vec<_> = old.as_object().unwrap().keys().cloned().collect();
        assert_eq!(
            keys,
            [
                "asOwner",
                "decideScope",
                "ownerAccountId",
                "viewerCanDecide"
            ]
        );
        assert_eq!(old["viewerCanDecide"], true);
    }
}
