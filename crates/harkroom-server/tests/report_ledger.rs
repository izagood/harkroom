//! 처음 요청한 스레드와 보고 장부(307, `core/report_ledger.rs`)를 실제 스키마에서 본다: 두 번·세 번 넘겨도 처음 값이 남음 · 예약으로 깬 턴 ·
//! 못 찾으면 작업 스레드와 까닭 · 결말마다 소식 하나 · 꺼져 있으면 아무것도 안 적음 · 기록이 실패해도 위임과 닫기는 그대로.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다). 스위치는 프로세스에서 한 번만 읽힌다 — nextest 가 시험마다
//! 프로세스를 따로 띄운다.
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::{answer_call, answer_report};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::turn_settle::settle_canceled_turn;
use harkroom_server::core::{report_ack, report_ledger, wake_origin};
use serde_json::{Value, json};
use sqlx::PgPool;

struct T {
    pool: PgPool,
    st: PostState,
    channel: String,
    human: Account,
    agents: Vec<Account>,
}

/// (채널, 스레드, 요청한 사람, 찾은 길, 까닭).
type Origin = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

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
    /// DB 가 없으면 `None`. 에이전트 넷(rl-0 ~ rl-3)과 채널 하나를 세운다.
    async fn new(switch: &str, ready: bool) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe {
            std::env::set_var("HARKROOM_REPORT_LEDGER", switch);
            std::env::set_var("HARKROOM_DELEGATION_IMPLICIT", "off");
        }
        let pool = PgPool::connect(&url).await.unwrap();
        if ready {
            report_ledger::enable();
        }
        let human = mk(&pool, "rl-alice", "human").await;
        let mut agents = Vec::new();
        for i in 0..4 {
            let a = mk(&pool, &format!("rl-{i}"), "agent").await;
            sqlx::query(
                "with c as (insert into agent_config(account_id, invoke_scope, owner_account_id) \
                            values ($1::uuid, 'owner', $2::uuid)) \
                 insert into agent_presence(account_id, expires_at) values ($1::uuid, now() + interval '5 minutes')",
            )
            .bind(&a.id)
            .bind(&human.id)
            .execute(&pool)
            .await
            .unwrap();
            agents.push(a);
        }
        let channel: String = sqlx::query_scalar(
            "insert into channel(name, kind, visibility, created_by) values ('rl-ch', 'standard', 'public', $1::uuid) returning id::text",
        )
        .bind(&human.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        let st = PostState {
            read: pool.clone(),
            write: pool.clone(),
            implicit_ok: true,
        };
        Some(T {
            pool,
            st,
            channel,
            human,
            agents,
        })
    }

    async fn post(&self, root: Option<&str>, author: &str, kind: &str, meta: Value) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', $4, $5) returning id::text",
        )
        .bind(&self.channel)
        .bind(root)
        .bind(author)
        .bind(kind)
        .bind(meta)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 사람이 새 스레드를 연다.
    async fn thread(&self) -> String {
        self.post(None, &self.human.id, "user", json!({})).await
    }

    /// 에이전트 `from` 이 스레드 `root` 에서 `to` 에게 넘긴다 — (위임 id, 위임 글 id).
    async fn call(
        &self,
        from: usize,
        to: usize,
        root: &str,
        cause: Option<&str>,
    ) -> (String, String) {
        let args = json!({ "channelId": self.channel, "threadRootId": root, "body": "해 줘",
                           "to": [self.agents[to].handle] });
        let out = answer_call(
            &self.st,
            &self.agents[from],
            &args,
            cause,
            None,
            cause.is_some(),
            true,
        )
        .await
        .expect("answered");
        let v: Value = serde_json::from_str(&out).unwrap();
        let v: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        let d = v["delegationId"]
            .as_str()
            .unwrap_or_else(|| panic!("{v}"))
            .to_owned();
        let m =
            sqlx::query_scalar("select message_id::text from team_delegation where id = $1::uuid")
                .bind(&d)
                .fetch_one(&self.pool)
                .await
                .unwrap();
        (d, m)
    }

    async fn report(&self, who: usize, root: &str) {
        let args = json!({ "channelId": self.channel, "threadRootId": root, "body": "끝", "checks": ["봤다"] });
        let out = answer_report(&self.st, &self.agents[who], &args, None, None, false)
            .await
            .expect("reported");
        assert!(!out.contains("\"isError\":true"), "{out}");
    }

    /// 에이전트 `who` 가 원인 글 `cause` 로 받은 턴의 임대. `delegation` 은 임대에 적힌 위임.
    async fn lease(&self, who: usize, root: &str, cause: &str, delegation: Option<&str>) {
        sqlx::query(
            "with o as (insert into operator(owner_account_id, name, token_hash) \
                        values ($1::uuid, md5(random()::text), md5(random()::text)) returning id) \
             insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, delegation_id) \
             select md5(random()::text), $2::uuid, o.id, $3::uuid, $4::uuid, $5::uuid, now() + interval '10 minutes', $6::uuid from o",
        )
        .bind(&self.human.id)
        .bind(&self.agents[who].id)
        .bind(cause)
        .bind(&self.channel)
        .bind(root)
        .bind(delegation)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// 사람 글 `source`(스레드 `root`)가 `who` 에게 시킨 일을, `who` 가 원인 글 `cause` 로 도는 턴의 임대에 적는다.
    async fn on_work(&self, who: usize, cause: &str, source: &str, root: &str, assignee: usize) {
        let done = sqlx::query(
            "with k as (insert into auth_work(id, root_id, requester_account_id, source_message_id, channel_id, thread_root_id, assignee_account_id) \
                        select g, g, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $5::uuid from gen_random_uuid() g returning id) \
             update secret_turn_lease l set auth_work_id = k.id from k where l.agent_id = $6::uuid and l.cause_message_id = $7::uuid",
        )
        .bind(&self.human.id)
        .bind(source)
        .bind(&self.channel)
        .bind(root)
        .bind(&self.agents[assignee].id)
        .bind(&self.agents[who].id)
        .bind(cause)
        .execute(&self.pool)
        .await
        .unwrap();
        assert_eq!(done.rows_affected(), 1);
    }

    async fn origin(&self, delegation: &str) -> Origin {
        sqlx::query_as(
            "select origin_channel_id::text, origin_root_id::text, origin_requester_id::text, origin_via, origin_miss \
               from team_delegation where id = $1::uuid",
        )
        .bind(delegation)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 처음 요청한 스레드 `root` 를 `via` 로 찾았다.
    fn found(&self, root: &str, via: &str) -> Origin {
        (
            Some(self.channel.clone()),
            Some(root.into()),
            Some(self.human.id.clone()),
            Some(via.into()),
            None,
        )
    }

    /// 작업 스레드 `root` 를 대신 적었다.
    fn instead(&self, root: &str, miss: &str) -> Origin {
        (
            Some(self.channel.clone()),
            Some(root.into()),
            None,
            Some("work_thread".into()),
            Some(miss.into()),
        )
    }

    /// 그 위임의 소식 — (종류, 대상, 이어받은 위임).
    async fn news(&self, delegation: &str) -> Vec<(String, String, Option<String>)> {
        sqlx::query_as(
            "select kind, subject, next_delegation_id::text from report_news where delegation_id = $1::uuid order by created_at, kind",
        )
        .bind(delegation)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// 의무가 있나, 있으면 담당의 의무가 모두 끝났나.
    async fn duty(&self, delegation: &str) -> Option<bool> {
        sqlx::query_scalar(
            "select settled_at is not null from report_duty where delegation_id = $1::uuid",
        )
        .bind(delegation)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    async fn outcome(&self, delegation: &str) -> Option<String> {
        sqlx::query_scalar(
            "select outcome from team_delegation_item where delegation_id = $1::uuid",
        )
        .bind(delegation)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

const LEAD_WOKEN: &str = "select count(*) from wake where reason = 'delegation_done'";

#[tokio::test]
async fn the_first_thread_survives_two_and_three_hops() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let (task, w1, w2, w3) = (
        t.thread().await,
        t.thread().await,
        t.thread().await,
        t.thread().await,
    );
    let ask = t.post(Some(&task), &t.human.id, "user", json!({})).await;
    let (d1, m1) = t.call(0, 1, &w1, Some(&ask)).await;
    assert_eq!(t.origin(&d1).await, t.found(&task, "human"));
    let (d2, m2) = t.call(1, 2, &w2, Some(&m1)).await;
    assert_eq!(t.origin(&d2).await, t.found(&task, "delegation"));
    let (d3, _) = t.call(2, 3, &w3, Some(&m2)).await;
    assert_eq!(t.origin(&d3).await, t.found(&task, "delegation"));
    // 결말로 깬 위임자(원인 = 자기 위임 글)가 이어서 넘겨도 같다.
    let (d4, _) = t.call(0, 2, &w1, Some(&m1)).await;
    assert_eq!(t.origin(&d4).await, t.found(&task, "delegation"));
    // 내가 넘기지도 받지도 않은 위임의 글은 복사하지 않는다.
    let (d5, _) = t.call(3, 0, &w3, Some(&m1)).await;
    assert_eq!(t.origin(&d5).await, t.instead(&w3, "no_lease"));
}

#[tokio::test]
async fn a_scheduled_turn_uses_its_lease_and_a_miss_keeps_the_reason() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let (task, work, deep) = (t.thread().await, t.thread().await, t.thread().await);
    let (d1, _) = t.call(0, 1, &work, Some(&task)).await;
    let (a, line) = (t.agents[1].id.clone(), json!({ "wake": {} }));

    // 예약으로 깬 담당 — 임대에 적힌 위임에서 복사한다.
    let wake = t.post(Some(&work), &a, "wake", line.clone()).await;
    t.lease(1, &work, &wake, Some(&d1)).await;
    let (d, _) = t.call(1, 2, &deep, Some(&wake)).await;
    assert_eq!(t.origin(&d).await, t.found(&task, "lease"));

    // 원인 글의 깨움에 위임이 둘이라 임대의 위임 id 가 비었다 — 작업 스레드와 까닭.
    let (other, _) = t.call(0, 1, &deep, Some(&task)).await;
    let many = t.post(Some(&work), &a, "wake", line.clone()).await;
    for (reason, del) in [("wake", &d1), ("mention", &other)] {
        sqlx::query(
            "insert into wake(origin, account_id, message_id, reason, wire_id, state, delegation_id) \
             values ('scheduled', $1::uuid, $2::uuid, $3, nextval(pg_get_serial_sequence('inbox', 'id')), 'delivered', $4::uuid)",
        )
        .bind(&a)
        .bind(&many)
        .bind(reason)
        .bind(del)
        .execute(&t.pool)
        .await
        .unwrap();
    }
    t.lease(1, &work, &many, None).await;
    let (d, m) = t.call(1, 2, &deep, Some(&many)).await;
    assert_eq!(t.origin(&d).await, t.instead(&deep, "many_delegations"));
    // 대신 적은 값을 복사한 위임도 「찾았다」로 세지 않는다.
    let (d, _) = t.call(2, 3, &work, Some(&m)).await;
    let mut want = t.instead(&deep, "inherited");
    want.3 = Some("delegation".into());
    assert_eq!(t.origin(&d).await, want);

    // 까닭마다 — 예약 줄 · 카드 · 에이전트의 글 · 사람이 일으킨 서버 줄.
    for (author, kind, meta, miss) in [
        (&a, "wake", line, "wake_line"),
        (&a, "user", json!({ "kind": "ask", "ask": {} }), "card"),
        (&t.agents[3].id, "user", json!({}), "other_post"),
        (&t.human.id, "system", json!({}), "other_post"),
    ] {
        let cause = t.post(Some(&work), author, kind, meta).await;
        t.lease(1, &work, &cause, None).await;
        let (d, _) = t.call(1, 2, &work, Some(&cause)).await;
        assert_eq!(t.origin(&d).await, t.instead(&work, miss), "{kind}");
    }
    // 임대의 위임이 남의 것 · 원인을 모름 · 앞 위임에 적힌 값이 없음.
    let foreign = t.post(Some(&work), &a, "wake", json!({})).await;
    t.lease(3, &work, &foreign, Some(&d1)).await;
    let (d, _) = t.call(3, 2, &work, Some(&foreign)).await;
    assert_eq!(t.origin(&d).await, t.instead(&work, "not_mine"));
    let (d, m) = t.call(0, 2, &work, None).await;
    assert_eq!(t.origin(&d).await, t.instead(&work, "no_cause"));
    sqlx::query("update team_delegation set origin_channel_id = null, origin_root_id = null where id = $1::uuid")
        .bind(&d)
        .execute(&t.pool)
        .await
        .unwrap();
    let (d, _) = t.call(2, 3, &work, Some(&m)).await;
    assert_eq!(t.origin(&d).await, t.instead(&work, "parent_unrecorded"));
}

/// 임대에 위임이 없어도 그 턴의 일이 적혀 있으면 그 뿌리(사람이 처음 시킨 글)의 스레드다 — 예약 줄 · 카드 · 서버 줄 · 에이전트의 글.
#[tokio::test]
async fn the_work_of_the_turn_names_the_first_thread() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    wake_origin::enable();
    let (task, work) = (t.thread().await, t.thread().await);
    let a = &t.agents[1].id;
    for (i, (author, kind, meta, miss)) in [
        (a, "wake", json!({ "wake": {} }), "wake_line"),
        (a, "user", json!({ "kind": "ask", "ask": {} }), "card"),
        (a, "system", json!({ "prWatch": {} }), "other_post"),
        (&t.agents[3].id, "user", json!({}), "other_post"),
    ]
    .into_iter()
    .enumerate()
    {
        let ask = t.post(Some(&task), &t.human.id, "user", json!({})).await;
        let cause = t.post(Some(&work), author, kind, meta.clone()).await;
        t.lease(1, &work, &cause, None).await;
        t.on_work(1, &cause, &ask, &task, 1).await;
        let (d, m) = t.call(1, 2, &work, Some(&cause)).await;
        assert_eq!(t.origin(&d).await, t.found(&task, "work"), "{i} {kind}");
        // 받은 쪽이 다시 넘겨도 물려받는다.
        let (d, _) = t.call(2, 3, &work, Some(&m)).await;
        assert_eq!(
            t.origin(&d).await,
            t.found(&task, "delegation"),
            "{i} {kind}"
        );

        // 그 일의 담당이 내가 아니면(남의 일을 빌린 턴) 쓰지 않는다.
        let cause = t.post(Some(&work), author, kind, meta).await;
        t.lease(1, &work, &cause, None).await;
        t.on_work(1, &cause, &ask, &task, 3).await;
        let (d, _) = t.call(1, 2, &work, Some(&cause)).await;
        assert_eq!(t.origin(&d).await, t.instead(&work, miss), "{i} {kind}");
    }
}

/// 앞 위임이 처음 스레드를 몰라도 이 턴의 일이 알면 거기서 되찾는다. 앞 위임이 아는 값은 바꾸지 않는다.
#[tokio::test]
async fn a_known_work_ends_the_inherited_miss() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    wake_origin::enable();
    let (task, other, work) = (t.thread().await, t.thread().await, t.thread().await);
    // 원인 글이 앞 위임 글이다 — 그 위임은 까닭만 있거나, 적힌 값이 없다.
    for blank in [false, true] {
        let (lost, m) = t.call(0, 1, &work, None).await;
        assert_eq!(t.origin(&lost).await, t.instead(&work, "no_cause"));
        if blank {
            sqlx::query("update team_delegation set origin_channel_id = null, origin_root_id = null where id = $1::uuid")
                .bind(&lost)
                .execute(&t.pool)
                .await
                .unwrap();
        }
        t.lease(1, &work, &m, Some(&lost)).await;
        let ask = t.post(Some(&task), &t.human.id, "user", json!({})).await;
        t.on_work(1, &m, &ask, &task, 1).await;
        let (d, _) = t.call(1, 2, &work, Some(&m)).await;
        assert_eq!(t.origin(&d).await, t.found(&task, "work"), "{blank}");
        // 임대에 적힌 위임이 모를 때도 같다.
        let line = t
            .post(Some(&work), &t.agents[1].id, "wake", json!({ "wake": {} }))
            .await;
        t.lease(1, &work, &line, Some(&lost)).await;
        let ask = t.post(Some(&task), &t.human.id, "user", json!({})).await;
        t.on_work(1, &line, &ask, &task, 1).await;
        let (d, _) = t.call(1, 2, &work, Some(&line)).await;
        assert_eq!(t.origin(&d).await, t.found(&task, "work"), "{blank}");
    }
    let (_, m) = t.call(0, 1, &work, Some(&task)).await;
    t.lease(1, &work, &m, None).await;
    t.on_work(1, &m, &other, &other, 1).await;
    let (d, _) = t.call(1, 2, &work, Some(&m)).await;
    assert_eq!(t.origin(&d).await, t.found(&task, "delegation"));
}

#[tokio::test]
async fn each_ending_is_one_news_row() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let one = |kind: &str, who: usize| vec![(kind.to_owned(), t.agents[who].id.clone(), None)];

    // 보고 → 「받음」으로 닫아도 소식은 하나다.
    let w = t.thread().await;
    let (d, _) = t.call(0, 1, &w, None).await;
    assert_eq!((t.duty(&d).await, t.news(&d).await), (Some(false), vec![]));
    t.report(1, &w).await;
    assert_eq!(t.outcome(&d).await.as_deref(), Some("reported"));
    assert_eq!(
        (t.duty(&d).await, t.news(&d).await),
        (Some(true), one("reported", 1))
    );
    let pair = [(d.clone(), t.agents[1].id.clone())];
    let closed = report_ack::close(&t.pool, &t.agents[0].id, &pair)
        .await
        .unwrap();
    assert_eq!(closed.len(), 1);
    assert_eq!(t.news(&d).await, one("reported", 1));

    // 대체 — 이어받은 위임이 적힌다.
    let w = t.thread().await;
    let (old, _) = t.call(0, 1, &w, None).await;
    let (new, _) = t.call(0, 1, &w, None).await;
    let mut want = one("superseded", 1);
    want[0].2 = Some(new.clone());
    assert_eq!((t.duty(&old).await, t.news(&old).await), (Some(true), want));
    assert_eq!(
        (t.duty(&new).await, t.news(&new).await),
        (Some(false), vec![])
    );

    // 담당을 멈춤 · 넘긴 쪽을 멈춤.
    settle_canceled_turn(&t.pool, &w, &t.agents[1].id, "").await;
    assert_eq!(
        (t.duty(&new).await, t.news(&new).await),
        (Some(true), one("stopped", 1))
    );
    let w = t.thread().await;
    let (d, _) = t.call(0, 1, &w, None).await;
    settle_canceled_turn(&t.pool, &w, &t.agents[0].id, "").await;
    assert_eq!(
        (t.duty(&d).await, t.news(&d).await),
        (Some(true), one("lead_stopped", 1))
    );

    // 위임 행이 지워지면 장부도 지워진다.
    sqlx::query("delete from team_delegation where id = $1::uuid")
        .bind(&d)
        .execute(&t.pool)
        .await
        .unwrap();
    assert_eq!((t.duty(&d).await, t.news(&d).await), (None, vec![]));
}

/// 결말의 종류가 늘면 실패한다 — `report_ledger` 의 `NEWS_SQL` 에 새 종류를 알릴지 정한 뒤 여기를 고친다.
#[tokio::test]
async fn every_outcome_has_a_decided_kind() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let defs: Vec<String> = sqlx::query_scalar(
        "select pg_get_constraintdef(oid) from pg_constraint \
          where conrelid = 'team_delegation_item'::regclass and contype = 'c' order by 1",
    )
    .fetch_all(&t.pool)
    .await
    .unwrap();
    let mut words: Vec<&str> = defs
        .iter()
        .filter(|d| d.contains("ARRAY["))
        .flat_map(|d| d.split('\'').skip(1).step_by(2))
        .collect();
    words.sort_unstable();
    assert_eq!(
        words,
        [
            "canceled",
            "closed",
            "delegator_close",
            "done",
            "failed",
            "idle",
            "max_age",
            "reported",
            "superseded",
            "timeout",
        ],
        "{defs:?}"
    );
}

#[tokio::test]
async fn off_writes_nothing_and_the_delegation_is_the_same() {
    let Some(t) = T::new("off", true).await else {
        return;
    };
    let (task, w) = (t.thread().await, t.thread().await);
    let (d, _) = t.call(0, 1, &w, Some(&task)).await;
    t.report(1, &w).await;
    assert_eq!(t.outcome(&d).await.as_deref(), Some("reported"));
    assert_eq!(t.count(LEAD_WOKEN).await, 1);
    assert_eq!(t.origin(&d).await, (None, None, None, None, None));
    assert_eq!(t.duty(&d).await, None);
    assert_eq!(t.count("select count(*) from report_news").await, 0);
}

/// 권한이 확인되지 않았으면(`enable` 전) 스위치가 `on` 이어도 적지 않는다.
#[tokio::test]
async fn on_without_privileges_writes_nothing() {
    let Some(t) = T::new("on", false).await else {
        return;
    };
    let w = t.thread().await;
    let (d, _) = t.call(0, 1, &w, Some(&w)).await;
    assert_eq!(t.origin(&d).await, (None, None, None, None, None));
    assert_eq!(t.duty(&d).await, None);
}

#[tokio::test]
async fn a_failed_record_stops_neither_the_delegation_nor_its_ending() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let w = t.thread().await;
    let (kept, _) = t.call(0, 1, &w, Some(&w)).await;
    sqlx::raw_sql(
        "create function rl_boom() returns trigger language plpgsql as $$ begin raise exception 'boom'; end $$; \
         create trigger rl_duty before insert on report_duty for each row execute function rl_boom(); \
         create trigger rl_news before insert on report_news for each row execute function rl_boom();",
    )
    .execute(&t.pool)
    .await
    .unwrap();
    // 의무를 못 여니 앞서 적은 스레드 칸도 함께 되돌아간다 — 반만 적힌 줄이 남지 않는다.
    let (d, _) = t.call(0, 2, &w, Some(&w)).await;
    assert_eq!(t.origin(&d).await, (None, None, None, None, None));
    assert_eq!(t.outcome(&d).await, None);
    // 소식을 못 적어도 보고는 의무를 닫고 위임자를 깨운다.
    t.report(1, &w).await;
    assert_eq!(t.outcome(&kept).await.as_deref(), Some("reported"));
    assert_eq!(t.count(LEAD_WOKEN).await, 1);
    assert_eq!(
        (t.duty(&kept).await, t.news(&kept).await),
        (Some(false), vec![])
    );
}

/// 마이그레이션 머리글의 GRANT 만으로 기동 확인을 지난다(읽기는 `pg_read_all_data`).
#[tokio::test]
async fn the_documented_grants_are_enough() {
    let Some(t) = T::new("on", false).await else {
        return;
    };
    let sql = include_str!("../migrations/307_report_ledger.sql");
    let role = format!("rl_role_{}", std::process::id());
    let grants: Vec<String> = sql
        .lines()
        .filter_map(|l| l.strip_prefix("--   grant "))
        .map(|l| format!("grant {}", l.replace("<쓰기 역할>", &role)))
        .collect();
    assert_eq!(grants.len(), 4, "{grants:?}");
    let mut tx = t.pool.begin().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "create role {role}; grant pg_read_all_data to {role}; {} ",
        grants.join(" ")
    )))
    .execute(&mut *tx)
    .await
    .unwrap();
    for (target, privilege) in report_ledger::PRIVILEGES {
        let ok: bool = match target.split_once('.') {
            Some((table, column)) => {
                sqlx::query_scalar("select has_column_privilege($1, $2, $3, $4)")
                    .bind(&role)
                    .bind(table)
                    .bind(column)
                    .bind(privilege)
                    .fetch_one(&mut *tx)
                    .await
                    .unwrap()
            }
            None => sqlx::query_scalar("select has_table_privilege($1, $2, $3)")
                .bind(&role)
                .bind(target)
                .bind(privilege)
                .fetch_one(&mut *tx)
                .await
                .unwrap(),
        };
        assert!(ok, "{privilege} on {target}");
    }
    // 역할은 트랜잭션과 함께 사라진다.
    tx.rollback().await.unwrap();
}
