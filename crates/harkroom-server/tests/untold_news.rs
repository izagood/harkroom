//! 안 알린 소식(316, `core/untold_news.rs`)을 실제 스키마에서 본다: 처음 요청한 스레드의 글에만 「알림」이 적힌다 · 두 스레드 양쪽에서 보인다 ·
//! 다시 넘긴 일의 소식도 맨 처음 넘긴 에이전트가 본다 · 못 보는 채널·다른 사람이 시킨 일·브랜치가 다른 PR 의 소식은 안 보인다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다. 스위치는 프로세스에서 한 번만 읽힌다 — nextest 가 시험마다 프로세스를 따로 띄운다.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::{answer, answer_report};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::turn_principal::{Side, filter_work_facts};
use harkroom_server::core::{report_fields, turn_context_facts, untold_news};
use serde_json::{Value, json};
use sqlx::PgPool;

struct T {
    pool: PgPool,
    st: PostState,
    human: String,
    /// 처음 요청한 스레드와 작업 스레드 — (채널, 머리).
    origin: (String, String),
    work: (String, String),
    lead: Account,
    worker: Account,
}

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &'static str, binds: &[&str]) {
    let mut q = sqlx::query(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(pool).await.unwrap();
}

async fn agent(pool: &PgPool, handle: &str, owner: &str) -> Account {
    let id = one(pool, "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", &[handle]).await;
    run(pool, "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)", &[&id, owner]).await;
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

fn inner(out: &str) -> Value {
    let v: Value = serde_json::from_str(out).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

impl T {
    async fn new(switch: &str) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe {
            std::env::set_var("HARKROOM_REPORT_FIELDS", switch);
            std::env::set_var("HARKROOM_DELEGATION_IMPLICIT", "off");
        }
        report_fields::enable();
        let pool = PgPool::connect(&url).await.unwrap();
        let human = one(&pool, "insert into account(handle, display_name, kind, login_id) values ('un-h', 'h', 'human', 'un-h') returning id::text", &[]).await;
        let lead = agent(&pool, "un-lead", &human).await;
        let worker = agent(&pool, "un-worker", &human).await;
        let mut spots = Vec::new();
        for name in ["un-ask", "un-work"] {
            let ch = one(&pool, "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'public', $2::uuid) returning id::text", &[name, &human]).await;
            let root = one(&pool, "insert into message(channel_id, author_id, body, kind, meta) values ($1::uuid, $2::uuid, 'x', 'user', '{}') returning id::text", &[&ch, &human]).await;
            spots.push((ch, root));
        }
        let work = spots.pop().unwrap();
        Some(T {
            st: PostState {
                read: pool.clone(),
                write: pool.clone(),
                implicit_ok: true,
            },
            origin: spots.pop().unwrap(),
            work,
            pool,
            human,
            lead,
            worker,
        })
    }

    /// 작업 스레드에서 `from` 이 `to` 에게 넘긴 위임(`parent` 아래). 시킨 사람은 처음 요청한 사람이다.
    async fn hand(&self, from: &str, to: &str, parent: Option<&str>) -> String {
        let m = one(&self.pool, "insert into message(channel_id, thread_root_id, author_id, body, kind, meta, principal_account_id) \
                    values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', '{}', $4::uuid) returning id::text",
            &[&self.work.0, &self.work.1, from, &self.human]).await;
        let d: String = sqlx::query_scalar(
            "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, origin_channel_id, origin_root_id, origin_requester_id, parent_delegation_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, $7::uuid, $8::uuid) returning id::text")
            .bind(&m).bind(from).bind(&self.work.0).bind(&self.work.1).bind(&self.origin.0).bind(&self.origin.1).bind(&self.human).bind(parent)
            .fetch_one(&self.pool).await.unwrap();
        run(&self.pool, "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)", &[&d, to]).await;
        run(
            &self.pool,
            "insert into report_duty(delegation_id) values ($1::uuid)",
            &[&d],
        )
        .await;
        d
    }

    async fn news(&self, d: &str, kind: &str, subject: &str) -> String {
        one(&self.pool, "insert into report_news(delegation_id, kind, subject) values ($1::uuid, $2, $3) returning id::text", &[d, kind, subject]).await
    }

    /// 머지된 PR 하나와 그 소식.
    async fn merged(&self, d: &str, number: i32, branch: &str) -> String {
        sqlx::query("insert into delegation_pr(delegation_id, agent_account_id, scope, number, branch, head_sha, state, ended_at) \
                     values ($1::uuid, $2::uuid, 'repo:o/r', $3, $4, repeat('a', 40), 'merged', now())")
            .bind(d).bind(&self.worker.id).bind(number).bind(branch)
            .execute(&self.pool).await.unwrap();
        self.news(d, "pr_merged", &format!("o/r#{number}")).await
    }

    async fn post(&self, who: &Account, at: &(String, String), news: &[&str]) -> (String, Value) {
        let args = json!({ "channelId": at.0, "threadRootId": at.1, "body": "머지됐습니다", "news": news });
        let out = answer(&self.st, who, &args, None, None, false)
            .await
            .expect("answered");
        let v = inner(&out);
        let id = v["message"]["id"]
            .as_str()
            .unwrap_or_else(|| panic!("{v}"))
            .to_owned();
        (id, v)
    }

    async fn told(&self, news: &str) -> Option<String> {
        sqlx::query_scalar("select told_message_id::text from report_news where id = $1::uuid")
            .bind(news)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn seen(&self, who: &Account, root: &str) -> Vec<String> {
        ids(&untold_news::read(&self.pool, &who.id, root).await.unwrap())
    }

    async fn tell(&self, message: &str, news: &str) -> Value {
        let args = json!({ "messageId": message, "news": [news] });
        inner(
            &untold_news::answer_told(&self.pool, &self.lead, &args)
                .await
                .unwrap(),
        )
    }
}

fn ids(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn only_a_post_in_the_asking_thread_counts_as_told() {
    let Some(t) = T::new("on").await else { return };
    let d = t.hand(&t.lead.id, &t.worker.id, None).await;
    let n = t.merged(&d, 7, "feat/a").await;
    assert_eq!(t.seen(&t.lead, &t.origin.1).await, std::slice::from_ref(&n));
    assert_eq!(t.seen(&t.lead, &t.work.1).await, std::slice::from_ref(&n));
    assert!(t.seen(&t.worker, &t.work.1).await.is_empty());

    // 작업 스레드의 글과 담당의 글은 적히지 않는다.
    t.post(&t.lead, &t.work, &[&n]).await;
    t.post(&t.worker, &t.origin, &[&n]).await;
    assert_eq!(t.told(&n).await, None);

    let (first, _) = t.post(&t.lead, &t.origin, &[&n]).await;
    assert_eq!(t.told(&n).await, Some(first.clone()));
    assert!(t.seen(&t.lead, &t.work.1).await.is_empty());
    t.post(&t.lead, &t.origin, &[&n]).await;
    assert_eq!(t.told(&n).await, Some(first.clone()));

    // 알린 글을 지우면 다시 안 알린 소식이고, 새 글이 대신 적힌다.
    run(
        &t.pool,
        "update message set deleted_at = now() where id = $1::uuid",
        &[&first],
    )
    .await;
    assert_eq!(t.seen(&t.lead, &t.origin.1).await, std::slice::from_ref(&n));
    let (next, _) = t.post(&t.lead, &t.origin, &[&n]).await;
    assert_eq!(t.told(&n).await, Some(next));
}

#[tokio::test]
async fn a_report_follows_the_same_rule() {
    let Some(t) = T::new("on").await else { return };
    let d = t.hand(&t.lead.id, &t.worker.id, None).await;
    let n = t.news(&d, "reported", &t.worker.id).await;
    for (at, told) in [(&t.work, false), (&t.origin, true)] {
        let args = json!({ "channelId": at.0, "threadRootId": at.1, "body": "끝", "checks": ["봤다"], "news": [n] });
        answer_report(&t.st, &t.lead, &args, None, None, false)
            .await
            .unwrap();
        assert_eq!(t.told(&n).await.is_some(), told);
    }
}

#[tokio::test]
async fn a_number_can_be_added_after_the_post() {
    let Some(t) = T::new("on").await else { return };
    let d = t.hand(&t.lead.id, &t.worker.id, None).await;
    let (work, _) = t.post(&t.lead, &t.work, &[]).await;
    let (post, _) = t.post(&t.lead, &t.origin, &[]).await;
    let (theirs, _) = t.post(&t.worker, &t.origin, &[]).await;
    let n = t.merged(&d, 7, "feat/a").await;
    for m in [&work, &theirs] {
        assert_eq!(t.tell(m, &n).await, json!({ "told": [] }));
    }
    assert_eq!(t.tell(&post, &n).await, json!({ "told": [n] }));
    assert_eq!(t.told(&n).await, Some(post));
    let bad = untold_news::answer_told(&t.pool, &t.lead, &json!({ "messageId": work, "news": [] }))
        .await
        .unwrap();
    assert_eq!(inner(&bad)["error"]["code"], "bad_request");
}

/// 작업 칸의 글·진행 줄·일을 넘기기 전의 글·머지보다 훨씬 앞선 글은 알린 글이 아니다 — 적을 때도, 적힌 뒤에 다시 볼 때도.
#[tokio::test]
async fn only_an_answer_people_can_read_counts() {
    let Some(t) = T::new("on").await else { return };
    let d = t.hand(&t.lead.id, &t.worker.id, None).await;
    run(
        &t.pool,
        "update team_delegation set created_at = now() - interval '3 hours'",
        &[],
    )
    .await;
    let (post, _) = t.post(&t.lead, &t.origin, &[]).await;
    let n = t.merged(&d, 7, "feat/a").await;
    let back =
        "update message set lane = 'human', kind = 'user', created_at = now() where id = $1::uuid";
    for bad in [
        "update message set lane = 'work' where id = $1::uuid",
        "update message set kind = 'progress' where id = $1::uuid",
        "update message set kind = 'wake' where id = $1::uuid",
        "update message set created_at = now() - interval '4 hours' where id = $1::uuid",
        "update message set created_at = now() - interval '31 minutes' where id = $1::uuid",
    ] {
        run(&t.pool, bad, &[&post]).await;
        assert_eq!(t.tell(&post, &n).await, json!({ "told": [] }), "{bad}");
        run(&t.pool, back, &[&post]).await;
        assert_eq!(t.tell(&post, &n).await, json!({ "told": [n] }), "{bad}");
        assert!(t.seen(&t.lead, &t.origin.1).await.is_empty(), "{bad}");
        run(&t.pool, bad, &[&post]).await;
        assert_eq!(
            t.seen(&t.lead, &t.origin.1).await,
            std::slice::from_ref(&n),
            "{bad}"
        );
        run(
            &t.pool,
            "update report_news set told_message_id = null, told_at = null where id = $1::uuid",
            &[&n],
        )
        .await;
        run(&t.pool, back, &[&post]).await;
    }
    // 서버가 머지를 늦게 알아챈 만큼은 봐준다. 보고 소식에는 이 시간이 없다.
    run(
        &t.pool,
        "update message set created_at = now() - interval '20 minutes' where id = $1::uuid",
        &[&post],
    )
    .await;
    assert_eq!(t.tell(&post, &n).await, json!({ "told": [n] }));
    run(
        &t.pool,
        "update message set created_at = now() - interval '2 hours' where id = $1::uuid",
        &[&post],
    )
    .await;
    let r = t.news(&d, "reported", &t.worker.id).await;
    assert_eq!(t.tell(&post, &r).await, json!({ "told": [r] }));
}

/// 다시 넘긴 일의 소식은 맨 처음 넘긴 에이전트도 보고 알릴 수 있다. 그 아래 일의 보고는 끝 소식이 아니다.
#[tokio::test]
async fn news_of_a_passed_on_job_reaches_the_first_lead() {
    let Some(t) = T::new("on").await else { return };
    let third = agent(&t.pool, "un-third", &t.human).await;
    let top = t.hand(&t.lead.id, &t.worker.id, None).await;
    t.news(&top, "reported", &t.worker.id).await;
    let under = t.hand(&t.worker.id, &third.id, Some(&top)).await;
    t.news(&under, "reported", &third.id).await;
    let n = t.merged(&under, 7, "feat/a").await;
    // PR 이 있는 일은 보고가 아니라 머지가 끝이다.
    assert_eq!(t.seen(&t.lead, &t.origin.1).await, std::slice::from_ref(&n));
    let (m, _) = t.post(&t.lead, &t.origin, &[&n]).await;
    assert_eq!(t.told(&n).await, Some(m));
}

#[tokio::test]
async fn hidden_channels_other_askers_and_other_branches_stay_out() {
    let Some(t) = T::new("on").await else { return };
    let d = t.hand(&t.lead.id, &t.worker.id, None).await;
    let n = t.merged(&d, 7, "feat/a").await;

    // 다른 사람이 시킨 턴에는 이 사람의 소식이 실리지 않는다.
    let other = one(&t.pool, "insert into account(handle, display_name, kind, login_id) values ('un-o', 'o', 'human', 'un-o') returning id::text", &[]).await;
    let facts = turn_context_facts::read_facts(&t.pool, &t.lead.id, &t.origin.1, &t.origin.0, None)
        .await
        .unwrap();
    assert_eq!(ids(&facts["untoldNews"]), std::slice::from_ref(&n));
    for (side, sees) in [
        (Side::Others(vec![other]), false),
        (Side::Others(vec![t.human.clone()]), true),
        (Side::Owner(t.human.clone()), true),
    ] {
        let f = filter_work_facts(&t.pool, &t.lead.id, &side, facts.clone())
            .await
            .unwrap();
        let text = turn_context_facts::work_facts_layer(&f)
            .map(|l| l.join("\n"))
            .unwrap_or_default();
        assert_eq!(text.contains(&n), sees, "{side:?}\n{text}");
        let out = untold_news::after(
            &t.pool,
            &t.lead,
            Some(&t.origin.1),
            &side,
            r#"{"content":[{"type":"text","text":"{}"}]}"#.into(),
        )
        .await;
        assert_eq!(inner(&out)["untoldNews"][0]["id"] == json!(n), sees);
    }

    // 같은 커밋이 다른 브랜치에도 이어졌으면 어느 일의 PR 인지 모른다.
    let two = t.hand(&t.lead.id, &t.worker.id, None).await;
    t.merged(&two, 7, "feat/b").await;
    assert!(t.seen(&t.lead, &t.origin.1).await.is_empty());
    run(
        &t.pool,
        "delete from delegation_pr where delegation_id = $1::uuid",
        &[&two],
    )
    .await;
    assert_eq!(t.seen(&t.lead, &t.origin.1).await, [n]);

    // 작업 채널을 못 보게 되면 처음 요청한 스레드에서도 안 보인다.
    run(
        &t.pool,
        "update channel set visibility = 'private' where id = $1::uuid",
        &[&t.work.0],
    )
    .await;
    assert!(t.seen(&t.lead, &t.origin.1).await.is_empty());
}

#[tokio::test]
async fn off_reads_and_writes_nothing() {
    let Some(t) = T::new("off").await else { return };
    let d = t.hand(&t.lead.id, &t.worker.id, None).await;
    let n = t.merged(&d, 7, "feat/a").await;
    let args = json!({ "channelId": t.origin.0, "threadRootId": t.origin.1, "body": "x", "news": "틀린 꼴도 버린다" });
    let v = inner(
        &answer(&t.st, &t.lead, &args, None, None, false)
            .await
            .unwrap(),
    );
    assert!(v["message"]["id"].is_string());
    t.post(&t.lead, &t.origin, &[&n]).await;
    assert_eq!(t.told(&n).await, None);
    assert!(
        untold_news::answer_told(&t.pool, &t.lead, &json!({}))
            .await
            .is_none()
    );
    let r = r#"{"content":[{"type":"text","text":"{}"}]}"#.to_owned();
    assert_eq!(
        untold_news::after(&t.pool, &t.lead, Some(&t.origin.1), &Side::Off, r.clone()).await,
        r
    );
    let facts = turn_context_facts::read_facts(&t.pool, &t.lead.id, &t.origin.1, &t.origin.0, None)
        .await
        .unwrap();
    assert!(facts.get("untoldNews").is_none());
}
