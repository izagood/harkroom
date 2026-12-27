//! 에이전트가 다른 에이전트의 모델·자격을 고르던 기능을 걷은 뒤 — 마이그레이션 270·274 와 임대 모델 차례(`core/lease_model.rs`)를
//! 실제 스키마에서 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::core::lease_model;
use sqlx::PgPool;

const M270: &str = include_str!("../migrations/270_drop_agent_set_thread_picks.sql");
const M274: &str = include_str!("../migrations/274_drop_agent_model_picks.sql");

async fn one(p: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(p).await.unwrap()
}

async fn run(p: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(p).await.unwrap();
}

async fn account(p: &PgPool, handle: &str, kind: &str) -> String {
    one(
        p,
        "insert into account(handle, display_name, kind, role, is_admin, login_id) \
         values ($1, $1, $2, 'member', false, case when $2 = 'human' then $1 end) returning id::text",
        &[handle, kind],
    )
    .await
}

struct World {
    owner: String,
    bot: String,
    op: String,
    ch: String,
}

impl World {
    async fn message(&self, p: &PgPool) -> String {
        one(
            p,
            "insert into message(channel_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
            &[&self.ch, &self.owner],
        )
        .await
    }

    /// 그 스레드·하네스로 뜬 턴의 모델. 칸이 없으면 빈 글자.
    async fn model(&self, p: &PgPool, root: &str, harness: &str) -> String {
        self.lease(p, root, harness)
            .await
            .and_then(|m| m.model)
            .unwrap_or_default()
    }

    /// 그 스레드·하네스로 뜬 턴의 임대에 실릴 모델·effort. 둘 다 없으면 `None`.
    async fn lease(
        &self,
        p: &PgPool,
        root: &str,
        harness: &str,
    ) -> Option<lease_model::LeaseModel> {
        let cause = self.message(p).await;
        let lease = one(
            p,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, harness, expires_at) \
             values (encode(sha256(convert_to($3::text, 'UTF8')), 'hex'), $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6, now() + interval '5 minutes') \
             returning id::text",
            &[&self.bot, &self.op, &cause, &self.ch, root, harness],
        )
        .await;
        lease_model::for_lease(p, &lease).await
    }
}

#[tokio::test]
async fn agent_set_rows_go_and_human_rows_stay() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let p = &PgPool::connect(&url).await.unwrap();
    let owner = account(p, "tpr-owner", "human").await;
    let bot = account(p, "tpr-bot", "agent").await;
    run(
        p,
        "insert into agent_config(account_id, owner_account_id, harness, model) \
         values ($1::uuid, $2::uuid, 'claude-code', 'own-model')",
        &[&bot, &owner],
    )
    .await;
    let op = one(
        p,
        "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
         values ($1::uuid, 'tpr-op', 'tpr-op-hash', now()) returning id::text",
        &[&owner],
    )
    .await;
    let ch = one(
        p,
        "insert into channel(name, kind, visibility, created_by) values ('tpr-ch', 'standard', 'public', $1::uuid) returning id::text",
        &[&owner],
    )
    .await;
    let w = World { owner, bot, op, ch };
    let line = one(
        p,
        "insert into exec_credential(name, kind, harnesses, operator_id, owner_account_id) \
         values ('tpr-local', 'local', array['claude-code'], $2::uuid, $1::uuid) returning id::text",
        &[&w.owner, &w.op],
    )
    .await;

    // 사람이 정한 스레드와 에이전트가 정한 스레드 — 모델·자격 둘 다.
    let by_human = w.message(p).await;
    let by_agent = w.message(p).await;
    for (root, kind) in [(&by_human, "human"), (&by_agent, "agent")] {
        run(
            p,
            "insert into thread_agent_model(thread_root_id, agent_id, harness, model, effort, set_by, set_by_kind) \
             values ($1::uuid, $2::uuid, 'claude-code', 'pinned', 'high', $3::uuid, $4)",
            &[root, &w.bot, &w.owner, kind],
        )
        .await;
        run(
            p,
            "insert into thread_agent_credential(thread_root_id, agent_id, credential_id, set_by, set_by_kind) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5)",
            &[root, &w.bot, &line, &w.owner, kind],
        )
        .await;
    }
    assert_eq!(w.model(p, &by_human, "claude-code").await, "pinned");
    assert_eq!(w.model(p, &by_agent, "claude-code").await, "pinned");

    const LEFT: &str = "select coalesce(string_agg(set_by_kind || ':' || (thread_root_id = $2::uuid)::text, ','), '') from ";
    // 두 번 돌아도 같다.
    for _ in 0..2 {
        sqlx::raw_sql(M270).execute(p).await.unwrap();
        for table in ["thread_agent_model", "thread_agent_credential"] {
            let left = one(
                p,
                &format!("{LEFT}{table} where agent_id = $1::uuid"),
                &[&w.bot, &by_human],
            )
            .await;
            assert_eq!(left, "human:true", "{table}");
        }
    }
    assert_eq!(
        one(
            p,
            "select model || '/' || effort || '/' || harness from thread_agent_model where thread_root_id = $1::uuid",
            &[&by_human]
        )
        .await,
        "pinned/high/claude-code"
    );
    // 사람이 정한 스레드는 그대로, 에이전트가 정했던 스레드는 에이전트의 제 설정으로 돈다.
    assert_eq!(w.model(p, &by_human, "claude-code").await, "pinned");
    assert_eq!(w.model(p, &by_agent, "claude-code").await, "own-model");

    // 기본 하네스 밖 턴에는 모델·effort 를 싣지 않는다.
    run(
        p,
        "insert into agent_harness(agent_id, harness, position) values ($1::uuid, 'codex', 2)",
        &[&w.bot],
    )
    .await;
    assert_eq!(w.lease(p, &by_agent, "codex").await, None);

    // 274 — 값이 든 옛 칸·표를 되살려 놓고 돌린다. 칸·표만 사라지고 줄과 에이전트 기본값·사람 지정은 남는다. 두 번 돌아도 같다.
    const OLD: &str = "select concat_ws(',', \
         (select string_agg(table_name || '.' || column_name, ',' order by table_name, column_name) from information_schema.columns \
           where table_schema = 'public' and (table_name, column_name) in \
             (('agent_config', 'agent_pickable_models'), ('agent_harness', 'model'), ('agent_harness', 'effort'))), \
         to_regclass('public.thread_agent_pick_count')::text)";
    assert_eq!(one(p, OLD, &[]).await, "", "틀 DB 는 274 까지 돌았다");
    sqlx::raw_sql(
        "alter table agent_config add column agent_pickable_models jsonb not null default '[]'; \
         alter table agent_harness add column model text, add column effort text; \
         update agent_harness set model = 'per-harness', effort = 'high'; \
         create table thread_agent_pick_count (thread_root_id uuid primary key references message(id) on delete cascade, n int not null default 0); \
         insert into thread_agent_pick_count(thread_root_id, n) select id, 1 from message",
    )
    .execute(p)
    .await
    .unwrap();
    assert_ne!(one(p, OLD, &[]).await, "");
    for _ in 0..2 {
        for sql in harkroom_server::migrate::split_statements(M274) {
            run(p, &sql, &[]).await;
        }
        assert_eq!(one(p, OLD, &[]).await, "");
        assert_eq!(
            one(
                p,
                "select string_agg(harness || ':' || position, ',' order by position) from agent_harness where agent_id = $1::uuid",
                &[&w.bot],
            )
            .await,
            "claude-code:1,codex:2"
        );
        assert_eq!(w.model(p, &by_human, "claude-code").await, "pinned");
        assert_eq!(w.model(p, &by_agent, "claude-code").await, "own-model");
        assert_eq!(w.lease(p, &by_agent, "codex").await, None);
    }
}
