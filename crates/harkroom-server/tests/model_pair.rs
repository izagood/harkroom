//! 모델과 연결의 짝(`core/model_pair.rs`)을 실제 스키마에서 본다 — 안 맞는 연결은 비켜 가고, 모르는 짝은 그대로 돌고, 남은 연결이
//! 없으면 이름과 고칠 곳을 적은 실패 글로 끝난다. 스위치가 꺼진 서버에서는 아무것도 바뀌지 않는다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::agent_combo_credential::{self as cc, Startup};
use harkroom_server::core::agent_secret_reveal as reveal;
use harkroom_server::core::mcp::msg_post::answer_fail;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::{cred_tier as ct, lease_pick as lp};
use serde_json::{Value, json};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

struct Fx {
    pool: PgPool,
    st: reveal::AgentSecretRevealState,
    owner: String,
    op: String,
    ch: String,
    /// 구독 풀 줄 · 직접 정한 주소의 키 줄.
    sub: String,
    key: String,
    secret: String,
}

impl Fx {
    async fn new(pool: PgPool) -> Fx {
        let st = reveal::load_state(pool.clone())
            .await
            .unwrap()
            .with_credential(true);
        let owner = one(
            &pool,
            "insert into account(handle, display_name, kind, login_id, role, is_admin) \
             values ('mp-owner', 'mp-owner', 'human', 'mp-owner', 'member', false) returning id::text",
            &[],
        )
        .await;
        let op = one(
            &pool,
            "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
             values ($1::uuid, 'mp-op', 'mp-op-hash', now()) returning id::text",
            &[&owner],
        )
        .await;
        let ch = one(
            &pool,
            "insert into channel(name, kind) values ('mp', 'standard') returning id::text",
            &[],
        )
        .await;
        let sub = one(
            &pool,
            "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
             values ('team pool', 'pool', array['claude-code'], $1::uuid, 'claude-code', 'mp', $2::uuid) returning id::text",
            &[&op, &owner],
        )
        .await;
        run(
            &pool,
            "insert into credential_presence(credential_id, operator_id, usable, capacity) \
             values ($1::uuid, $2::uuid, 9, 9)",
            &[&sub, &op],
        )
        .await;
        let secret = one(
            &pool,
            "insert into secret(name, kind, owner_account_id) values ('mp-key', 'text', $1::uuid) returning id::text",
            &[&owner],
        )
        .await;
        let link = one(
            &pool,
            "insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
             values ('mp-link', 'https://llm.example.com', $1::uuid, 'mp-key', $2::uuid) returning id::text",
            &[&secret, &owner],
        )
        .await;
        let key = one(
            &pool,
            "insert into exec_credential(name, kind, harnesses, key_link_id) \
             values ('team key', 'key', array['claude-code'], $1::uuid) returning id::text",
            &[&link],
        )
        .await;
        Fx {
            pool,
            st,
            owner,
            op,
            ch,
            sub,
            key,
            secret,
        }
    }

    /// 그 모델을 쓰는 에이전트 — 줄은 준 차례대로 1·2단계, 첫 줄이 기본이다. 새 스레드와 함께 돌려준다.
    async fn agent(&self, handle: &str, model: &str, lines: &[&str]) -> (String, String) {
        let p = &self.pool;
        let bot = one(
            p,
            "insert into account(handle, display_name, kind, role, is_admin) \
             values ($1, $1, 'agent', 'member', false) returning id::text",
            &[handle],
        )
        .await;
        run(
            p,
            "insert into agent_config(account_id, owner_account_id, model) values ($1::uuid, $2::uuid, $3)",
            &[&bot, &self.owner, model],
        )
        .await;
        run(
            p,
            "insert into agent_exec_credential_set(agent_id) values ($1::uuid)",
            &[&bot],
        )
        .await;
        run(
            p,
            "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid)",
            &[&self.secret, &bot, &self.owner],
        )
        .await;
        for (i, l) in lines.iter().enumerate() {
            run(
                p,
                "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
                 values ($1::uuid, $2::uuid, $3::int = 0, $3::int, $3::smallint + 1, $4::uuid)",
                &[&bot, l, &i.to_string(), &self.owner],
            )
            .await;
        }
        let root = self.message().await;
        (bot, root)
    }

    async fn message(&self) -> String {
        one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
            &[&self.ch, &self.owner],
        )
        .await
    }

    /// (기동 답, 임대 발급이 고른 줄) — 둘은 늘 같은 판정이다.
    async fn asks(&self, bot: &str, root: &str) -> (Result<String, &'static str>, String) {
        let Startup::Chosen(v) = cc::startup_credential(&self.st, bot, &self.op, Some(root))
            .await
            .unwrap();
        let cause = self.message().await;
        let lease = one(
            &self.pool,
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at) \
             values ($3, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, now() + interval '1 hour') returning id::text",
            &[bot, &self.op, &cause, &self.ch, root],
        )
        .await;
        let mut tx = self.pool.begin().await.unwrap();
        let pick = lp::pick_for_lease(
            &mut tx,
            &lp::Turn {
                lease_id: &lease,
                agent_id: bot,
                operator_id: &self.op,
                channel_id: &self.ch,
                thread_root_id: root,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let picked = match pick {
            lp::LeasePick::Noted { id, .. } => id,
            lp::LeasePick::Gap { sub, .. } => sub.to_owned(),
            lp::LeasePick::Wait { .. } => "wait".to_owned(),
        };
        (
            v.map(|c| c.id().unwrap_or("local").to_owned())
                .map_err(|d| d.reason()),
            picked,
        )
    }

    /// 러너가 올리는 거절 글을 그대로 올리고, 선 글의 (본문, 실패 칸)을 읽는다.
    async fn fail(&self, bot: &str, root: &str) -> (String, Value) {
        let me = Account {
            id: bot.into(),
            handle: "mp".into(),
            display_name: "mp".into(),
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "online".into(),
            status_text: None,
            avatar_attachment_id: None,
        };
        let post = PostState {
            read: self.pool.clone(),
            write: self.pool.clone(),
            implicit_ok: true,
        };
        let args = json!({ "channelId": self.ch, "threadRootId": root, "body": "러너 글", "retryable": false,
                           "code": "provider_lane", "laneCode": "combo_unusable" });
        let out = answer_fail(&post, &me, &args, None, None, true)
            .await
            .expect("failure post");
        assert!(!out.contains("\"isError\":true"), "{out}");
        let row = one(
            &self.pool,
            "select json_build_array(body, meta -> 'failure')::text from message \
              where thread_root_id = $1::uuid and author_id = $2::uuid order by seq desc limit 1",
            &[root, bot],
        )
        .await;
        let v: Value = serde_json::from_str(&row).unwrap();
        (v[0].as_str().unwrap().to_owned(), v[1].clone())
    }
}

async fn connect() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(PgPool::connect(&url).await.unwrap())
}

#[tokio::test]
async fn a_line_that_cannot_use_the_model_is_skipped_or_refused_with_names() {
    let Some(pool) = connect().await else { return };
    ct::enable(ct::Mode::On);
    let fx = Fx::new(pool).await;
    let same = |id: &str| (Ok(id.to_owned()), id.to_owned());

    // ① 맞는 짝·모르는 모델은 전처럼 첫 단계 그대로다.
    for (i, model) in ["opus", "my-model"].into_iter().enumerate() {
        let (bot, root) = fx
            .agent(&format!("mp-fit-{i}"), model, &[&fx.sub, &fx.key])
            .await;
        assert_eq!(fx.asks(&bot, &root).await, same(&fx.sub), "{model}");
    }

    // ② 구독이 못 쓰는 모델이면 다음 단계의 키로 간다. 직접 정한 주소는 맞는지 몰라 막지 않는다.
    let (bot, root) = fx.agent("mp-skip", "glm-4.6", &[&fx.sub, &fx.key]).await;
    assert_eq!(fx.asks(&bot, &root).await, same(&fx.key));

    // ③ 스레드에서 맞는 모델을 고르면 다시 첫 단계다.
    run(
        &fx.pool,
        "insert into thread_agent_model(thread_root_id, agent_id, harness, model, set_by, set_by_kind) \
         values ($1::uuid, $2::uuid, 'claude-code', 'opus', $3::uuid, 'human')",
        &[&root, &bot, &fx.owner],
    )
    .await;
    assert_eq!(fx.asks(&bot, &root).await, same(&fx.sub));

    // ④ 남은 연결이 없으면 거절하고, 실패 글에 연결·모델·고칠 곳을 적는다.
    let (bot, root) = fx.agent("mp-none", "glm-4.6", &[&fx.sub]).await;
    assert_eq!(
        fx.asks(&bot, &root).await,
        (Err("model_mismatch"), "combo_unusable".to_owned())
    );
    let (body, failure) = fx.fail(&bot, &root).await;
    assert!(
        body.contains("「team pool」 연결은 glm-4.6 모델을 쓸 수 없")
            && body.contains("에이전트 설정의 모델"),
        "{body}"
    );
    assert_eq!(
        failure["modelMismatch"],
        json!({ "connection": "team pool", "model": "glm-4.6", "from": "agent" })
    );
    assert_eq!(failure["credentialId"], json!(fx.sub));
    assert_eq!(failure["laneCode"], "combo_unusable");

    // ⑤ 짝 문제가 아닌 같은 코드의 실패 글은 러너가 적은 그대로다.
    let (bot, root) = fx.agent("mp-other", "opus", &[&fx.sub]).await;
    let (body, failure) = fx.fail(&bot, &root).await;
    assert_eq!(body, "러너 글");
    assert!(failure.get("modelMismatch").is_none());

    // ⑥ 주인이 아닌 사람이 고른 스레드 모델로는 다음 단계로 가지 않는다. 같은 모델을 주인이 고르면 간다.
    let other = one(
        &fx.pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ('mp-member', 'mp-member', 'human', 'mp-member', 'member', false) returning id::text",
        &[],
    )
    .await;
    let (bot, root) = fx.agent("mp-held", "opus", &[&fx.sub, &fx.key]).await;
    run(
        &fx.pool,
        "insert into thread_agent_model(thread_root_id, agent_id, harness, model, set_by, set_by_kind) \
         values ($1::uuid, $2::uuid, 'claude-code', 'glm-4.6', $3::uuid, 'human')",
        &[&root, &bot, &other],
    )
    .await;
    assert_eq!(
        fx.asks(&bot, &root).await,
        (Err("model_mismatch"), "combo_unusable".to_owned())
    );
    let (body, failure) = fx.fail(&bot, &root).await;
    assert!(
        body.contains("에이전트 책임자만") && !body.contains("대신 쓸 연결"),
        "{body}"
    );
    assert_eq!(
        failure["modelMismatch"],
        json!({ "connection": "team pool", "model": "glm-4.6", "from": "thread", "holdsTier": true })
    );
    // 같은 단계에 모델과 맞는 키가 모든 기기에서 모델 서버에 닿지 못해도 붙든 단계는 풀리지 않는다 — 뒤 단계의 키로 가지 않고
    // 그 키로 돌아 닿지 못한 까닭이 드러난다.
    let near = one(
        &fx.pool,
        "with l as (insert into exec_key_link(name, base_url, secret_id, secret_name, created_by) \
           values ('mp-near', 'https://near.example.com', $1::uuid, 'mp-key', $2::uuid) returning id) \
         insert into exec_credential(name, kind, harnesses, key_link_id) \
         select 'near key', 'key', array['claude-code'], l.id from l returning id::text",
        &[&fx.secret, &fx.owner],
    )
    .await;
    run(
        &fx.pool,
        "insert into agent_exec_credential(agent_id, credential_id, is_default, position, tier, added_by) \
         values ($1::uuid, $2::uuid, false, 5, 1, $3::uuid)",
        &[&bot, &near, &fx.owner],
    )
    .await;
    assert_eq!(fx.asks(&bot, &root).await, same(&near));
    run(
        &fx.pool,
        "insert into exec_credential_limit(credential_id, operator_id, reason, until, noted_at) \
         values ($1::uuid, $2::uuid, 'unreachable', now() + interval '10 minutes', now())",
        &[&near, &fx.op],
    )
    .await;
    assert_eq!(fx.asks(&bot, &root).await, same(&near));
    // 주인이 고른 모델이면 닿지 못한 단계를 지나 다음 단계로 간다.
    run(
        &fx.pool,
        "update thread_agent_model set set_by = $1::uuid where agent_id = $2::uuid",
        &[&fx.owner, &bot],
    )
    .await;
    assert_eq!(fx.asks(&bot, &root).await, same(&fx.key));
    run(
        &fx.pool,
        "delete from agent_exec_credential where agent_id = $1::uuid and credential_id = $2::uuid",
        &[&bot, &near],
    )
    .await;
    run(
        &fx.pool,
        "update thread_agent_model set set_by = $1::uuid where agent_id = $2::uuid",
        &[&fx.owner, &bot],
    )
    .await;
    assert_eq!(fx.asks(&bot, &root).await, same(&fx.key));
}

#[tokio::test]
async fn a_server_without_the_switch_starts_the_turn_as_before() {
    let Some(pool) = connect().await else { return };
    let fx = Fx::new(pool).await;
    let (bot, root) = fx.agent("mp-off", "glm-4.6", &[&fx.sub, &fx.key]).await;
    assert_eq!(
        fx.asks(&bot, &root).await,
        (Ok(fx.sub.clone()), fx.sub.clone())
    );
    let (body, failure) = fx.fail(&bot, &root).await;
    assert_eq!(body, "러너 글");
    assert!(failure.get("modelMismatch").is_none());
}
