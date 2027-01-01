//! PR 과 위임을 잇는 기록(308, `core/pr_link.rs`)을 실제 스키마에서 본다: 위임이 닫힌 뒤의 CI 실패와 머지 · 6시간을 넘긴 읽기 · 새 커밋 · 한 위임에
//! PR 여럿 · 남의 PR 은 안 이음 · 꺼져 있으면 아무것도 안 적음 · 기록이 실패해도 push·감시·머지는 그대로.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다). 스위치는 프로세스에서 한 번만 읽힌다 — nextest 가 시험마다
//! 프로세스를 따로 띄운다.
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::pr_link::{self, Due};
use harkroom_server::core::pr_watch_status::{Check, Status, report_status};
use harkroom_server::core::work_push::{PushBody, note};
use sqlx::PgPool;

const REPO: &str = "o/r";
const SCOPE: &str = "repo:o/r";
const TOKEN: &str = "pl-token";

struct T {
    pool: PgPool,
    st: PostState,
    channel: String,
    human: String,
    lead: String,
    bot: String,
    operator: String,
}

fn sha(c: char) -> String {
    c.to_string().repeat(40)
}

fn status(state: &str, head: char, checks: &[&str]) -> Status {
    Status {
        state: state.into(),
        head: sha(head),
        checks: checks
            .iter()
            .enumerate()
            .map(|(i, c)| Check {
                name: format!("c{i}"),
                conclusion: (*c).into(),
            })
            .collect(),
        ..Status::default()
    }
}

impl T {
    async fn new(switch: &str, ready: bool) -> Option<T> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        unsafe { std::env::set_var("HARKROOM_PR_LINK", switch) };
        let pool = PgPool::connect(&url).await.unwrap();
        if ready {
            pr_link::enable();
        }
        let mut t = T {
            st: PostState {
                read: pool.clone(),
                write: pool.clone(),
                implicit_ok: false,
            },
            pool,
            channel: String::new(),
            human: String::new(),
            lead: String::new(),
            bot: String::new(),
            operator: String::new(),
        };
        t.human = t
            .one("insert into account(handle, display_name, kind, login_id) values ('pl-human', 'h', 'human', 'pl-human') returning id::text", &[])
            .await;
        t.lead = t.agent("pl-lead").await;
        t.bot = t.agent("pl-bot").await;
        t.channel = t
            .one("insert into channel(name, kind, visibility, created_by) values ('pl-ch', 'standard', 'public', $1::uuid) returning id::text", &[&t.human])
            .await;
        t.operator = t
            .one("insert into operator(name, owner_account_id, token_hash) values ('pl-op', $1::uuid, 'x') returning id::text", &[&t.human])
            .await;
        t.grant(&t.bot).await;
        Some(t)
    }

    async fn one(&self, sql: &'static str, binds: &[&str]) -> String {
        let mut q = sqlx::query_scalar(sql);
        for b in binds {
            q = q.bind(*b);
        }
        q.fetch_one(&self.pool).await.unwrap()
    }

    async fn run(&self, sql: &'static str, binds: &[&str]) {
        let mut q = sqlx::query(sql);
        for b in binds {
            q = q.bind(*b);
        }
        q.execute(&self.pool).await.unwrap();
    }

    async fn agent(&self, handle: &str) -> String {
        let id = self
            .one("insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", &[handle])
            .await;
        self.run(
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&id, &self.human],
        )
        .await;
        id
    }

    async fn grant(&self, agent: &str) {
        self.run(
            "insert into account_grant(account_id, capability, scope, granted_by, expires_at) \
             values ($1::uuid, 'repo.merge', 'repo:o/r', $2::uuid, now() + interval '1 day')",
            &[agent, &self.human],
        )
        .await;
    }

    async fn post(&self, root: Option<&str>, author: &str) -> String {
        sqlx::query_scalar(
            "insert into message(channel_id, thread_root_id, author_id, body, kind, meta) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', 'user', '{}') returning id::text",
        )
        .bind(&self.channel)
        .bind(root)
        .bind(author)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 넘긴 쪽 → `to`. (위임 id, 위임 글 id). 보고 의무도 함께 선다(장부가 켜져 있을 때처럼).
    async fn call(&self, root: &str, to: &str) -> (String, String) {
        let m = self.post(Some(root), &self.lead).await;
        let d = self
            .one(
                "insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at) \
                 values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour') returning id::text",
                &[&m, &self.lead, &self.channel, root],
            )
            .await;
        self.run("insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)", &[&d, to])
            .await;
        self.run(
            "insert into report_duty(delegation_id) values ($1::uuid)",
            &[&d],
        )
        .await;
        (d, m)
    }

    async fn close(&self, d: &str) {
        self.run("update team_delegation_item set outcome = 'reported', closed_at = now() where delegation_id = $1::uuid", &[d])
            .await;
    }

    /// `agent` 가 원인 글 `cause` 로 받은 턴에서 `branch` 에 `head` 를 올린다. 턴은 곧 끝난다.
    async fn push(
        &self,
        agent: &str,
        root: &str,
        cause: &str,
        d: Option<&str>,
        branch: &str,
        head: char,
    ) {
        let lease: String = sqlx::query_scalar(
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, expires_at, delegation_id) \
             values ($1, $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, now() + interval '10 minutes', $7::uuid) returning id::text",
        )
        .bind(format!("pl-{head}-{branch}"))
        .bind(agent)
        .bind(&self.operator)
        .bind(cause)
        .bind(&self.channel)
        .bind(root)
        .bind(d)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        self.run(
            "update secret_turn_lease set token_hash = $2 where id = $1::uuid",
            &[&lease, &harkroom_server::auth::hash_token(TOKEN)],
        )
        .await;
        let b = PushBody {
            lease_id: lease.clone(),
            token: TOKEN.into(),
            repo: "O/R".into(),
            branch: branch.into(),
            head_sha: sha(head),
            remote_at: branch
                .starts_with("early/")
                .then(|| "2020-01-01T00:00:00Z".into()),
        };
        note(&self.pool, agent, &self.operator, &b).await.unwrap();
        pr_link::pushed(&self.pool, &b).await;
        self.run(
            "update secret_turn_lease set ended_at = now(), token_hash = md5(random()::text) where id = $1::uuid",
            &[&lease],
        )
        .await;
    }

    /// 그 head 를 올린 push 의 (위임, 찾은 길).
    async fn via(&self, head: char) -> Option<(String, String)> {
        sqlx::query_as(
            "select q.delegation_id::text, q.via from delegation_push q join work_push w on w.id = q.push_id where w.head_sha = $1",
        )
        .bind(sha(head))
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }

    async fn pr(&self, d: &str, number: i32) -> Option<(String, String, String)> {
        sqlx::query_as(
            "select state, left(head_sha, 1), checks from delegation_pr where delegation_id = $1::uuid and number = $2",
        )
        .bind(d)
        .bind(number)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }

    async fn pr_id(&self, number: i32) -> String {
        sqlx::query_scalar("select id::text from delegation_pr where number = $1")
            .bind(number)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn news(&self, d: &str) -> Vec<(String, String)> {
        sqlx::query_as("select kind, subject from report_news where delegation_id = $1::uuid order by created_at, kind")
            .bind(d)
            .fetch_all(&self.pool)
            .await
            .unwrap()
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql).fetch_one(&self.pool).await.unwrap()
    }

    /// 줄과 깨움의 수 — 이 기록은 어느 것도 늘리지 않는다.
    async fn noise(&self) -> (i64, i64, i64) {
        (
            self.count("select count(*) from message").await,
            self.count("select count(*) from wake").await,
            self.count("select count(*) from inbox").await,
        )
    }

    /// 이은 PR 을 읽은 지 오래된 것으로 만든다.
    async fn rewind(&self) {
        self.run(
            "update delegation_pr set polled_at = now() - interval '2 hours'",
            &[],
        )
        .await;
    }
}

fn row(state: &str, head: &str, checks: &str) -> Option<(String, String, String)> {
    Some((state.into(), head.into(), checks.into()))
}

fn said(kind: &str, subject: String) -> (String, String) {
    (kind.into(), subject)
}

/// GitHub 이 말한 올린 시각이 임대보다 이르면 그 턴이 올린 것이 아니라 잇지 않는다.
#[tokio::test]
async fn a_head_that_was_there_before_the_turn_is_not_linked() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let root = t.post(None, &t.human).await;
    let (d, m) = t.call(&root, &t.bot).await;
    t.push(&t.bot, &root, &m, Some(&d), "early/x", 'a').await;
    assert_eq!(t.via('a').await, None);
    t.push(&t.bot, &root, &m, Some(&d), "feat/x", 'b').await;
    assert_eq!(t.via('b').await, Some((d, "lease".into())));
}

/// 완료 보고로 위임이 닫힌 뒤 CI 가 실패하고, 새 커밋을 올려 고치고, 6시간도 넘겨 머지된다 — 모두 그 위임에 적히고 줄도 깨움도 없다.
#[tokio::test]
async fn a_closed_delegation_still_gets_its_failure_and_merge() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let root = t.post(None, &t.human).await;
    let (d, m) = t.call(&root, &t.bot).await;
    t.push(&t.bot, &root, &m, Some(&d), "feat/x", 'a').await;
    assert_eq!(t.via('a').await, Some((d.clone(), "lease".into())));

    // 번호를 아직 모른다 — 오퍼레이터가 브랜치로 찾아 준다. 방금 물었으면 다시 주지 않는다.
    let due = pr_link::due(&t.pool, &t.bot).await;
    let [(push, repo, branch, head)] = &due.pushes[..] else {
        panic!("{due:?}")
    };
    assert_eq!(
        (repo.as_str(), branch.as_str(), head),
        (REPO, "feat/x", &sha('a'))
    );
    assert_eq!(pr_link::due(&t.pool, &t.bot).await, Due::default());
    assert!(!pr_link::found(&t.pool, &t.lead, push, 7).await.unwrap());
    assert!(pr_link::found(&t.pool, &t.bot, push, 7).await.unwrap());
    assert_eq!(t.pr(&d, 7).await, row("open", "a", "unknown"));

    t.close(&d).await;
    let quiet = t.noise().await;
    let id = t.pr_id(7).await;
    let due = pr_link::due(&t.pool, &t.bot).await;
    assert_eq!(
        (due.prs, due.pushes.len()),
        (vec![(id.clone(), REPO.into(), 7, sha('a'))], 0)
    );
    let report = async |s: Status| report_status(&t.st, &t.bot, &id, &s).await.unwrap();
    assert_eq!(
        report(status("OPEN", 'a', &["SUCCESS", "FAILURE"])).await,
        Ok((false, "open"))
    );
    assert_eq!(t.pr(&d, 7).await, row("open", "a", "failed"));
    let failed = said("pr_ci_failed", format!("o/r#7@{}", sha('a')));
    assert_eq!(t.news(&d).await, vec![failed.clone()]);
    // 같은 head 를 다시 돌려 또 실패해도 소식은 하나다.
    report(status("OPEN", 'a', &["SUCCESS", "IN_PROGRESS"]))
        .await
        .unwrap();
    assert_eq!(t.pr(&d, 7).await, row("open", "a", "running"));
    report(status("OPEN", 'a', &["SUCCESS", "FAILURE"]))
        .await
        .unwrap();
    assert_eq!(t.news(&d).await.len(), 1);

    // 같은 이름의 새 실행에 밀려 취소된 체크는 실패가 아니다. 새 실행이 없는 취소는 실패다.
    let named = |checks: &[(&str, &str)]| Status {
        checks: checks
            .iter()
            .map(|(n, c)| Check {
                name: (*n).into(),
                conclusion: (*c).into(),
            })
            .collect(),
        ..status("OPEN", 'a', &[])
    };
    for (now, want) in [
        ("SUCCESS", "passed"),
        ("IN_PROGRESS", "running"),
        ("FAILURE", "failed"),
        ("CANCELLED", "failed"),
    ] {
        report(named(&[("x", "CANCELLED"), ("x", now), ("y", "SUCCESS")]))
            .await
            .unwrap();
        assert_eq!(t.pr(&d, 7).await, row("open", "a", want), "{now}");
    }

    // 사흘이 지나도 끊기지 않고, 새 커밋이 올라와도 같은 줄이 이어진다.
    t.run("update delegation_pr set linked_at = now() - interval '3 days', changed_at = now() - interval '3 days'", &[])
        .await;
    t.rewind().await;
    assert_eq!(pr_link::due(&t.pool, &t.bot).await.prs.len(), 1);
    assert_eq!(pr_link::due(&t.pool, &t.bot).await.prs.len(), 0);
    report(status("OPEN", 'b', &["FAILURE"])).await.unwrap();
    assert_eq!(t.pr(&d, 7).await, row("open", "b", "failed"));
    report(status("OPEN", 'c', &["SUCCESS"])).await.unwrap();
    assert_eq!(t.pr(&d, 7).await, row("open", "c", "passed"));
    assert_eq!(
        report(status("MERGED", 'c', &["SUCCESS"])).await,
        Ok((false, "done"))
    );
    assert_eq!(
        t.news(&d).await,
        vec![
            failed,
            said("pr_ci_failed", format!("o/r#7@{}", sha('b'))),
            said("pr_merged", "o/r#7".into())
        ]
    );
    // 끝난 PR 은 다시 내주지도 받지도 않는다.
    t.rewind().await;
    assert_eq!(pr_link::due(&t.pool, &t.bot).await, Due::default());
    assert_eq!(report(status("OPEN", 'c', &[])).await, Err("not_found"));
    assert_eq!(t.noise().await, quiet, "줄도 깨움도 늘지 않는다");
}

/// 손으로 건 감시가 새 커밋이나 6시간으로 끝나도 이은 PR 은 계속 읽는다. 감시가 열려 있는 동안은 두 번 읽지 않는다.
#[tokio::test]
async fn it_goes_on_after_a_hand_made_watch_ends() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let root = t.post(None, &t.human).await;
    let (d, m) = t.call(&root, &t.bot).await;
    t.push(&t.bot, &root, &m, Some(&d), "feat/x", 'a').await;
    let watch = async |head: char| {
        let w = t
            .one("insert into pr_watch(repo, number, head, until, expires_at) values ('o/r', 7, $1, 'checks', now() + interval '6 hours') returning id::text", &[&sha(head)])
            .await;
        t.run("insert into pr_watch_subscriber(watch_id, account_id, channel_id, thread_root_id) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)", &[&w, &t.bot, &t.channel, &root])
            .await;
        w
    };
    let w = watch('a').await;
    // 감시의 보고가 PR 번호를 알려 준다.
    let r = report_status(&t.st, &t.bot, &w, &status("OPEN", 'a', &["IN_PROGRESS"])).await;
    assert_eq!(r.unwrap(), Ok((true, "open")));
    assert_eq!(t.pr(&d, 7).await, row("open", "a", "running"));
    assert_eq!(pr_link::due(&t.pool, &t.bot).await, Due::default());
    // 새 커밋 — 감시는 전처럼 끝나고, 이은 PR 은 이어진다.
    let r = report_status(&t.st, &t.bot, &w, &status("OPEN", 'b', &["FAILURE"])).await;
    assert_eq!(r.unwrap(), Ok((true, "gone")));
    assert_eq!(t.pr(&d, 7).await, row("open", "b", "failed"));
    assert_eq!(pr_link::due(&t.pool, &t.bot).await.prs.len(), 1);
    // 6시간이 지난 감시.
    let w = watch('b').await;
    t.rewind().await;
    assert_eq!(pr_link::due(&t.pool, &t.bot).await.prs.len(), 0);
    t.run(
        "update pr_watch set expires_at = now() - interval '1 second' where id = $1::uuid",
        &[&w],
    )
    .await;
    assert_eq!(pr_link::due(&t.pool, &t.bot).await.prs.len(), 1);
}

/// 한 위임에 PR 둘 — 따로 적힌다. 다른 위임의 PR 은 섞이지 않는다. 머지 보고는 넘긴 쪽이 해도 만든 위임에 간다.
#[tokio::test]
async fn one_delegation_can_have_several_pull_requests() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let root = t.post(None, &t.human).await;
    let (d, m) = t.call(&root, &t.bot).await;
    t.push(&t.bot, &root, &m, Some(&d), "feat/x", 'a').await;
    t.push(&t.bot, &root, &m, None, "feat/y", 'b').await;
    assert_eq!(t.via('b').await, Some((d.clone(), "cause".into())));
    let other = t.post(None, &t.human).await;
    let (d2, m2) = t.call(&other, &t.bot).await;
    t.push(&t.bot, &other, &m2, Some(&d2), "feat/z", 'c').await;
    t.close(&d).await;
    assert_eq!(pr_link::due(&t.pool, &t.bot).await.pushes.len(), 3);

    pr_link::merged(&t.pool, SCOPE, 1, &sha('a')).await;
    pr_link::seen(&t.pool, "O/R", 2, &status("CLOSED", 'b', &[])).await;
    pr_link::seen(&t.pool, REPO, 3, &status("OPEN", 'c', &["FAILURE"])).await;
    assert_eq!(
        t.news(&d).await,
        vec![
            said("pr_merged", "o/r#1".into()),
            said("pr_closed", "o/r#2".into())
        ]
    );
    assert_eq!(t.news(&d2).await.len(), 1);
    // 다시 연 PR 은 이어지고, 머지된 PR 은 늦게 온 옛 값으로 되돌아가지 않는다.
    pr_link::seen(&t.pool, REPO, 2, &status("OPEN", 'b', &[])).await;
    pr_link::seen(&t.pool, REPO, 1, &status("OPEN", 'a', &[])).await;
    assert_eq!(t.pr(&d, 2).await.unwrap().0, "open");
    assert_eq!(t.pr(&d, 1).await.unwrap().0, "merged");
}

/// 읽을 때가 된 것이 한 번에 내줄 수보다 많아도 뒤 번호가 밀리지 않는다 — 앞 것이 다시 때가 되어도 오래 안 읽은 것이 먼저다. push 도 같다.
#[tokio::test]
async fn more_than_one_batch_takes_turns() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let root = t.post(None, &t.human).await;
    let (d, m) = t.call(&root, &t.bot).await;
    for n in 0..12 {
        let branch = format!("feat/{n:02}");
        t.push(&t.bot, &root, &m, Some(&d), &branch, 'a').await;
    }
    let mut branches = std::collections::BTreeSet::new();
    for want in [10, 12] {
        let got = pr_link::due(&t.pool, &t.bot).await.pushes;
        assert_eq!(got.len(), 10);
        branches.extend(got.into_iter().map(|p| p.2));
        assert_eq!(branches.len(), want, "{branches:?}");
        t.run(
            "update delegation_push set looked_at = looked_at - interval '2 minutes'",
            &[],
        )
        .await;
    }

    t.run(
        "insert into delegation_pr(delegation_id, scope, number, branch, agent_account_id, requester_account_id, head_sha) \
         select $1::uuid, 'repo:o/r', n, 'feat/' || lpad((n - 1)::text, 2, '0'), $2::uuid, $3::uuid, repeat('a', 40) from generate_series(1, 12) n",
        &[&d, &t.bot, &t.human],
    )
    .await;
    let mut numbers = std::collections::BTreeSet::new();
    for want in [10, 12] {
        let got = pr_link::due(&t.pool, &t.bot).await;
        assert_eq!((got.prs.len(), got.pushes.len()), (10, 0));
        numbers.extend(got.prs.into_iter().map(|p| p.2));
        assert_eq!(numbers.len(), want, "{numbers:?}");
        t.run(
            "update delegation_pr set polled_at = polled_at - interval '2 minutes'",
            &[],
        )
        .await;
    }
}

/// 위임을 찾는 길의 차례와, 이으면 안 되는 것.
#[tokio::test]
async fn only_the_pushers_own_work_is_linked() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    let root = t.post(None, &t.human).await;
    let (d, m) = t.call(&root, &t.bot).await;
    // 예약처럼 임대에 위임이 없는 턴 — 그 스레드에 열린 받은 위임이 하나면 그것이다.
    let line = t.post(Some(&root), &t.bot).await;
    t.push(&t.bot, &root, &line, None, "feat/x", 'a').await;
    assert_eq!(t.via('a').await, Some((d.clone(), "thread".into())));
    // 닫힌 뒤 같은 브랜치에 올린 고침.
    t.close(&d).await;
    t.push(&t.bot, &root, &line, None, "feat/x", 'b').await;
    assert_eq!(t.via('b').await, Some((d.clone(), "branch".into())));
    // 열린 것이 둘이면 짐작하지 않는다.
    t.call(&root, &t.bot).await;
    t.call(&root, &t.bot).await;
    t.push(&t.bot, &root, &line, None, "feat/new", 'c').await;
    assert_eq!(t.via('c').await, None);
    // 넘긴 쪽이 올린 것은 넘긴 위임의 것이 아니다. 임대에 그 위임이 적혀 있어도 그렇다.
    t.push(&t.lead, &root, &m, Some(&d), "feat/lead", 'd').await;
    assert_eq!(t.via('d').await, None);
    // 올린 적 없는 head 의 PR(남의 PR 을 지켜봄)은 잇지 않는다.
    pr_link::seen(&t.pool, REPO, 9, &status("OPEN", 'e', &["FAILURE"])).await;
    assert_eq!(t.count("select count(*) from delegation_pr").await, 0);

    // 허가가 없으면 읽으라고 내주지 않고 보고도 받지 않는다. 남의 이은 PR 은 없는 것과 같다.
    pr_link::seen(&t.pool, REPO, 7, &status("OPEN", 'b', &[])).await;
    let id = t.pr_id(7).await;
    let s = status("OPEN", 'b', &["FAILURE"]);
    assert_eq!(
        report_status(&t.st, &t.lead, &id, &s).await.unwrap(),
        Err("not_found")
    );
    t.run("delete from account_grant", &[]).await;
    t.rewind().await;
    assert_eq!(pr_link::due(&t.pool, &t.bot).await, Due::default());
    assert_eq!(
        report_status(&t.st, &t.bot, &id, &s).await.unwrap(),
        Err("not_granted")
    );
    assert_eq!(t.pr(&d, 7).await, row("open", "b", "unknown"));
}

/// 꺼져 있거나 권한이 없으면 아무것도 적지 않고 내주지 않는다.
async fn writes_nothing(switch: &str, ready: bool) {
    let Some(t) = T::new(switch, ready).await else {
        return;
    };
    let root = t.post(None, &t.human).await;
    let (d, m) = t.call(&root, &t.bot).await;
    t.push(&t.bot, &root, &m, Some(&d), "feat/x", 'a').await;
    pr_link::seen(&t.pool, REPO, 7, &status("OPEN", 'a', &["FAILURE"])).await;
    pr_link::merged(&t.pool, SCOPE, 7, &sha('a')).await;
    assert_eq!(pr_link::due(&t.pool, &t.bot).await, Due::default());
    assert_eq!(t.count("select count(*) from work_push").await, 1);
    for sql in [
        "select count(*) from delegation_push",
        "select count(*) from delegation_pr",
        "select count(*) from report_news",
    ] {
        assert_eq!(t.count(sql).await, 0, "{sql}");
    }
}

#[tokio::test]
async fn off_writes_nothing() {
    writes_nothing("off", true).await;
}

#[tokio::test]
async fn missing_privileges_write_nothing() {
    writes_nothing("on", false).await;
}

/// 표가 망가져도 push 기록과 감시 보고는 그대로 된다.
#[tokio::test]
async fn a_broken_record_blocks_nothing() {
    let Some(t) = T::new("on", true).await else {
        return;
    };
    t.run("alter table delegation_push rename to gone_push", &[])
        .await;
    t.run("alter table delegation_pr rename to gone_pr", &[])
        .await;
    let root = t.post(None, &t.human).await;
    let (d, m) = t.call(&root, &t.bot).await;
    t.push(&t.bot, &root, &m, Some(&d), "feat/x", 'a').await;
    assert_eq!(t.count("select count(*) from work_push").await, 1);
    pr_link::merged(&t.pool, SCOPE, 7, &sha('a')).await;
    assert_eq!(pr_link::due(&t.pool, &t.bot).await, Due::default());
    let w = t
        .one("insert into pr_watch(repo, number, head, until, expires_at) values ('o/r', 7, $1, 'checks', now() + interval '6 hours') returning id::text", &[&sha('a')])
        .await;
    t.run("insert into pr_watch_subscriber(watch_id, account_id, channel_id, thread_root_id) values ($1::uuid, $2::uuid, $3::uuid, $4::uuid)", &[&w, &t.bot, &t.channel, &root])
        .await;
    let r = report_status(&t.st, &t.bot, &w, &status("OPEN", 'a', &["SUCCESS"])).await;
    assert_eq!(r.unwrap(), Ok((true, "done")));
}

/// 마이그레이션 머리글의 GRANT 가 308 의 표에 필요한 권한을 다 준다(나머지 표는 앞 묶음이 준다).
#[tokio::test]
async fn the_documented_grants_are_enough() {
    let Some(t) = T::new("on", false).await else {
        return;
    };
    let role = format!("pl_role_{}", std::process::id());
    let grants: Vec<String> = include_str!("../migrations/308_delegation_pr.sql")
        .lines()
        .filter_map(|l| l.strip_prefix("--   grant "))
        .map(|l| format!("grant {}", l.replace("<쓰기 역할>", &role)))
        .collect();
    assert_eq!(grants.len(), 3, "{grants:?}");
    let mut tx = t.pool.begin().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "create role {role}; {}",
        grants.join(" ")
    )))
    .execute(&mut *tx)
    .await
    .unwrap();
    for (target, privilege) in pr_link::PRIVILEGES {
        if !target.starts_with("delegation_p") {
            continue;
        }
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
    tx.rollback().await.unwrap();
}
