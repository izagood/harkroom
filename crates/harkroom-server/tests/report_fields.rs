//! 완료 보고의 새 칸(309, `core/report_fields.rs`)을 실제 스키마에서 본다: 새 칸이 있는 보고 · 없는 옛 보고 · 꺼짐 · 남의 소식 · 먼저 적힌 글이
//! 이김 · 기록이 실패해도 보고는 섬.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다). 스위치는 프로세스에서 한 번만 읽힌다 — nextest 가 시험마다
//! 프로세스를 따로 띄운다.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::lifecycle;
use harkroom_server::core::mcp::msg_post::answer_report;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::report_fields;
use serde_json::{Value, json};
use sqlx::PgPool;

struct T {
    pool: PgPool,
    st: PostState,
    channel: String,
    root: String,
    agents: Vec<Account>,
}

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member', false) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(pool)
    .await
    .unwrap();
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

impl T {
    /// DB 가 없으면 `None`. 에이전트 셋(rf-0 ~ rf-2)과 채널·스레드 하나를 세운다.
    async fn new(switch: &str, ready: bool) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe {
            std::env::set_var("HARKROOM_REPORT_FIELDS", switch);
            std::env::set_var("HARKROOM_DELEGATION_IMPLICIT", "off");
        }
        let pool = PgPool::connect(&url).await.unwrap();
        if ready {
            report_fields::enable();
        }
        let human = mk(&pool, "rf-alice", "human").await;
        let mut agents = Vec::new();
        for i in 0..3 {
            let a = mk(&pool, &format!("rf-{i}"), "agent").await;
            sqlx::query(
                "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
            )
            .bind(&a.id)
            .bind(&human.id)
            .execute(&pool)
            .await
            .unwrap();
            agents.push(a);
        }
        let channel: String = sqlx::query_scalar(
            "insert into channel(name, kind, visibility, created_by) values ('rf-ch', 'standard', 'public', $1::uuid) returning id::text",
        )
        .bind(&human.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let root: String = sqlx::query_scalar(
            "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text",
        )
        .bind(&channel)
        .bind(&human.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        Some(T {
            st: PostState {
                read: pool.clone(),
                write: pool.clone(),
                implicit_ok: true,
            },
            pool,
            channel,
            root,
            agents,
        })
    }

    /// `lead` 가 넘긴 위임의 소식 하나.
    async fn news(&self, lead: usize) -> String {
        sqlx::query_scalar(
            "with m as (insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
                        values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', '{}') returning id), \
                  d as (insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, origin_channel_id, origin_root_id) \
                        select id, $3::uuid, $1::uuid, $2::uuid, $1::uuid, $2::uuid from m returning id), \
                  r as (insert into report_duty(delegation_id) select id from d returning delegation_id) \
             insert into report_news(delegation_id, kind, subject) select delegation_id, 'reported', 'x' from r returning id::text",
        )
        .bind(&self.channel)
        .bind(&self.root)
        .bind(&self.agents[lead].id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// `who` 의 보고에 `extra` 를 더해 올린다 — 도구의 답.
    async fn answer(&self, who: usize, extra: Value) -> Value {
        let mut args = json!({ "channelId": self.channel, "threadRootId": self.root, "body": "끝",
                               "checks": ["봤다"], "remaining": ["남음"] });
        for (k, v) in extra.as_object().unwrap() {
            args[k] = v.clone();
        }
        let out = answer_report(&self.st, &self.agents[who], &args, None, None, false)
            .await
            .expect("answered");
        let v: Value = serde_json::from_str(&out).unwrap();
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// 올라간 보고의 (글 id, `meta.report`).
    async fn report(&self, who: usize, extra: Value) -> (String, Value) {
        let v = self.answer(who, extra).await;
        let id: String = sqlx::query_scalar(
            "select id::text from message where author_id = $1::uuid and meta->>'kind' = 'report' order by seq desc limit 1",
        )
        .bind(&self.agents[who].id)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
        .unwrap_or_else(|| panic!("no report: {v}"));
        assert!(v.get("error").is_none(), "{v}");
        let meta = sqlx::query_scalar("select meta->'report' from message where id = $1::uuid")
            .bind(&id)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        (id, meta)
    }

    /// 그 소식을 알린 글. 때도 함께 찼나 본다.
    async fn told(&self, news: &str) -> Option<String> {
        let (id, at): (Option<String>, bool) = sqlx::query_as(
            "select told_message_id::text, told_at is not null from report_news where id = $1::uuid",
        )
        .bind(news)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        assert_eq!(id.is_some(), at);
        id
    }

    async fn reports(&self) -> i64 {
        sqlx::query_scalar("select count(*) from message where meta->>'kind' = 'report'")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

fn old() -> Value {
    json!({ "checks": ["봤다"], "remaining": ["남음"] })
}

#[tokio::test]
async fn new_fields_are_kept_and_an_old_report_is_accepted() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let (a, b) = (t.news(0).await, t.news(0).await);
    let (id, meta) = t
        .report(
            0,
            json!({ "unverified": ["실기기"], "process": "까닭", "news": [b, a, a] }),
        )
        .await;
    let mut want = old();
    want["unverified"] = json!(["실기기"]);
    want["process"] = json!("까닭");
    assert_eq!(meta, want);
    assert_eq!(t.told(&a).await, Some(id.clone()));
    assert_eq!(t.told(&b).await, Some(id));

    let (_, meta) = t.report(0, json!({})).await;
    assert_eq!(meta, old());

    // 틀린 꼴이면 글을 올리지 않는다.
    let before = t.reports().await;
    let v = t.answer(0, json!({ "news": ["x"] })).await;
    assert_eq!(v["error"]["code"], "bad_request");
    assert_eq!(t.reports().await, before);
}

/// 남의 소식·담당으로 받은 일의 소식·없는 id 는 말없이 건너뛰고, 답은 내 소식만 적은 보고와 칸이 같다.
#[tokio::test]
async fn only_the_lead_marks_its_news_and_the_first_report_wins() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let (mine, theirs) = (t.news(0).await, t.news(1).await);
    let gone = "11111111-2222-4333-8444-555555555555";
    let keys = |v: &Value| {
        v.as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<Vec<String>>()
    };
    let plain = t.answer(2, json!({})).await;
    for news in [&theirs, &gone.to_owned()] {
        let v = t.answer(2, json!({ "news": [news] })).await;
        assert_eq!(keys(&v), keys(&plain));
    }
    let (first, meta) = t.report(0, json!({ "news": [theirs, gone, mine] })).await;
    assert_eq!(meta, old());
    assert_eq!(t.told(&theirs).await, None);
    assert_eq!(t.told(&mine).await, Some(first.clone()));
    t.report(0, json!({ "news": [mine] })).await;
    assert_eq!(t.told(&mine).await, Some(first));
}

async fn ignores_the_fields(t: T) {
    let n = t.news(0).await;
    // 틀린 꼴도 모르는 키로 버린다.
    for extra in [
        json!({ "unverified": ["u"], "process": "p", "news": [n] }),
        json!({ "unverified": 1, "process": [], "news": ["x"] }),
    ] {
        assert_eq!(t.report(0, extra).await.1, old());
    }
    assert_eq!(t.told(&n).await, None);
    let list = lifecycle::tools_list(Some(true));
    assert_eq!(report_fields::tools_list(list), list);
}

#[tokio::test]
async fn off_is_the_same_as_before() {
    let Some(t) = T::new("off", true).await else {
        return;
    };
    ignores_the_fields(t).await;
}

/// 권한이 확인되지 않았으면(`enable` 전) 스위치가 `on` 이어도 꺼진 것과 같다.
#[tokio::test]
async fn on_without_privileges_is_off() {
    let Some(t) = T::new("on", false).await else {
        return;
    };
    ignores_the_fields(t).await;
}

#[tokio::test]
async fn on_lists_the_fields() {
    let Some(_t) = T::new("on", true).await else {
        return;
    };
    let list = report_fields::tools_list(lifecycle::tools_list(Some(true))).unwrap();
    let v: Value = serde_json::from_str(list).unwrap();
    let tool = v["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "message.report")
        .unwrap();
    for k in ["unverified", "process", "news"] {
        assert!(tool["inputSchema"]["properties"][k].is_object(), "{k}");
    }
    assert_eq!(
        tool["inputSchema"]["required"],
        json!(["channelId", "body", "checks"])
    );
}

#[tokio::test]
async fn a_failed_record_does_not_stop_the_report() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let n = t.news(0).await;
    sqlx::raw_sql(
        "create function rf_boom() returns trigger language plpgsql as $$ begin raise exception 'boom'; end $$; \
         create trigger rf_told before update on report_news for each row execute function rf_boom();",
    )
    .execute(&t.pool)
    .await
    .unwrap();
    let (_, meta) = t.report(0, json!({ "process": "까닭", "news": [n] })).await;
    assert_eq!(meta["process"], "까닭");
    assert_eq!(t.told(&n).await, None);
}

/// 307·309 머리글의 GRANT 만으로 기동 확인을 지난다(읽기는 `pg_read_all_data`). 잠그고 고치는 문장도 그 권한으로 돈다.
#[tokio::test]
async fn the_documented_grant_is_enough() {
    let Some(t) = T::new("on", false).await else {
        return;
    };
    let role = format!("rf_role_{}", std::process::id());
    let grants: Vec<String> = include_str!("../migrations/309_report_news_told.sql")
        .lines()
        .filter_map(|l| l.strip_prefix("--   grant "))
        .map(|l| format!("grant {}", l.replace("<쓰기 역할>", &role)))
        .collect();
    assert_eq!(grants.len(), 1, "{grants:?}");
    let mut tx = t.pool.begin().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "create role {role}; grant pg_read_all_data to {role}; {} set local role {role}; \
         select id from report_news for update; \
         update report_news set told_message_id = null, told_at = null;",
        grants.join(" ")
    )))
    .execute(&mut *tx)
    .await
    .unwrap();
    for (target, privilege) in report_fields::PRIVILEGES {
        let ok: bool = match target.split_once('.') {
            Some((table, column)) => sqlx::query_scalar("select has_column_privilege($1, $2, $3)")
                .bind(table)
                .bind(column)
                .bind(privilege)
                .fetch_one(&mut *tx)
                .await
                .unwrap(),
            None => sqlx::query_scalar("select has_table_privilege($1, $2)")
                .bind(target)
                .bind(privilege)
                .fetch_one(&mut *tx)
                .await
                .unwrap(),
        };
        assert!(ok, "{privilege} on {target}");
    }
    tx.rollback().await.unwrap();
}
