//! 검토 판정 기록(MG1)을 실제 Postgres 로 본다 — 누가 적을 수 있는지, 마지막 줄만 세는지, 덧쌓기만 되는지.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::review_verdict::{
    Gates, Input, Match, Now, Standing, latest, record, standing,
};
use harkroom_server::core::turn_lease::{Issue, Issued, issue};
use sqlx::PgPool;

const H1: &str = "0123456789abcdef0123456789abcdef01234567";
const H2: &str = "89abcdef0123456789abcdef0123456789abcdef";
const BASE: &str = "fedcba9876543210fedcba9876543210fedcba98";

async fn account(admin: &PgPool, handle: &str, kind: &str) -> String {
    sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
    )
    .bind(handle)
    .bind(kind)
    .fetch_one(admin)
    .await
    .unwrap()
}

/// 에이전트 하나 + 그 에이전트를 부른 사람 글 + 임대.
async fn agent_with_lease(
    admin: &PgPool,
    handle: &str,
    owner: &str,
    op: &str,
    ch: &str,
) -> (String, Issued) {
    let agent = account(admin, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&agent)
    .bind(owner)
    .execute(admin)
    .await
    .unwrap();
    let m: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind, principal_account_id) \
         values ($1::uuid, $2::uuid, 'x', 'user', $2::uuid) returning id::text",
    )
    .bind(ch)
    .bind(owner)
    .fetch_one(admin)
    .await
    .unwrap();
    sqlx::query(
        "insert into wake(origin, account_id, message_id, reason, wire_id, state) values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending')",
    )
    .bind(&agent)
    .bind(&m)
    .execute(admin)
    .await
    .unwrap();
    let l = match issue(admin, &agent, op, &m, None).await.unwrap() {
        Issue::Ok(x) => x,
        other => panic!("expected a lease, got {other:?}"),
    };
    (agent, l)
}

async fn grant(admin: &PgPool, agent: &str, owner: &str, cap: &str, scope: &str) {
    sqlx::query(
        "insert into account_grant(account_id, capability, scope, granted_by) values ($1::uuid, $2, $3, $4::uuid)",
    )
    .bind(agent)
    .bind(cap)
    .bind(scope)
    .bind(owner)
    .execute(admin)
    .await
    .unwrap();
}

fn input(repo: &str, number: i64, verdict: &str, head: &str, diff: &str) -> Input {
    Input {
        repo: repo.into(),
        number,
        gate: "security".into(),
        verdict: verdict.into(),
        head: head.into(),
        diff_id: diff.into(),
        base_ref: "main".into(),
        base_sha: BASE.into(),
    }
}

async fn rows(admin: &PgPool) -> i64 {
    sqlx::query_scalar("select count(*) from review_verdict")
        .fetch_one(admin)
        .await
        .unwrap()
}

#[tokio::test]
async fn only_the_gate_reviewer_records_and_only_the_last_line_counts() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let owner = account(&admin, "rv_owner", "human").await;
    let op: String = sqlx::query_scalar(
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'op-rv', md5(random()::text)) returning id::text",
    )
    .bind(&owner)
    .fetch_one(&admin)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind) values ('rv-rs', 'standard') returning id::text",
    )
    .fetch_one(&admin)
    .await
    .unwrap();
    let (reviewer, rl) = agent_with_lease(&admin, "rv_reviewer", &owner, &op, &ch).await;
    let (builder, bl) = agent_with_lease(&admin, "rv_builder", &owner, &op, &ch).await;
    grant(&admin, &reviewer, &owner, "repo.read", "repo:o/r").await;
    grant(&admin, &builder, &owner, "repo.merge", "repo:o/r").await;
    let gates = Gates::parse(Some(&format!("security={reviewer}")));
    let d1 = "b".repeat(64);

    // 검토자가 아닌 에이전트는 못 적는다 — 머지 권한이 있어도.
    let r = record(
        &admin,
        &gates,
        &builder,
        &op,
        &bl.lease_id,
        &bl.token,
        &input("o/r", 7, "ok", H1, &d1),
    )
    .await
    .unwrap();
    assert_eq!(r, Err("not_reviewer"));
    // 검토자라도 모르는 게이트는 못 적는다.
    let mut other_gate = input("o/r", 7, "ok", H1, &d1);
    other_gate.gate = "designer".into();
    let r = record(
        &admin,
        &gates,
        &reviewer,
        &op,
        &rl.lease_id,
        &rl.token,
        &other_gate,
    )
    .await
    .unwrap();
    assert_eq!(r, Err("not_reviewer"));
    // 검토자 목록이 비면(설정 없음·꼴 틀림) 아무도 못 적는다.
    let r = record(
        &admin,
        &Gates::parse(Some("security=nope")),
        &reviewer,
        &op,
        &rl.lease_id,
        &rl.token,
        &input("o/r", 7, "ok", H1, &d1),
    )
    .await
    .unwrap();
    assert_eq!(r, Err("not_reviewer"));
    // 남의 임대·틀린 토큰·다른 오퍼레이터.
    let r = record(
        &admin,
        &gates,
        &reviewer,
        &op,
        &bl.lease_id,
        &bl.token,
        &input("o/r", 7, "ok", H1, &d1),
    )
    .await
    .unwrap();
    assert_eq!(
        r,
        Err("lease_invalid"),
        "검토자 이름으로 남의 임대를 내밀어도 안 된다"
    );
    let r = record(
        &admin,
        &gates,
        &reviewer,
        &op,
        &rl.lease_id,
        "wrong",
        &input("o/r", 7, "ok", H1, &d1),
    )
    .await
    .unwrap();
    assert_eq!(r, Err("lease_invalid"));
    let r = record(
        &admin,
        &gates,
        &reviewer,
        "00000000-0000-4000-8000-000000000009",
        &rl.lease_id,
        &rl.token,
        &input("o/r", 7, "ok", H1, &d1),
    )
    .await
    .unwrap();
    assert_eq!(r, Err("lease_invalid"));
    // 읽을 권한이 없는 저장소·저장소 꼴이 아닌 이름.
    let r = record(
        &admin,
        &gates,
        &reviewer,
        &op,
        &rl.lease_id,
        &rl.token,
        &input("o/other", 7, "ok", H1, &d1),
    )
    .await
    .unwrap();
    assert_eq!(r, Err("not_granted"));
    let r = record(
        &admin,
        &gates,
        &reviewer,
        &op,
        &rl.lease_id,
        &rl.token,
        &input("not a repo", 7, "ok", H1, &d1),
    )
    .await
    .unwrap();
    assert_eq!(r, Err("bad_repo"));
    assert_eq!(rows(&admin).await, 0, "거절은 한 줄도 남기지 않는다");
    assert!(
        latest(&admin, "o/r", 7, "security")
            .await
            .unwrap()
            .is_none()
    );

    // 검토자가 OK 를 적는다 — 저장소는 소문자로, 검토자는 임대의 에이전트로.
    let ok1 = record(
        &admin,
        &gates,
        &reviewer,
        &op,
        &rl.lease_id,
        &rl.token,
        &input("O/R", 7, "ok", H1, &d1),
    )
    .await
    .unwrap()
    .expect("recorded");
    assert_eq!(ok1.repo, "o/r");
    let (repo, rid, lid): (String, String, Option<String>) = sqlx::query_as(
        "select repo, reviewer_id::text, lease_id::text from review_verdict where id = $1::uuid",
    )
    .bind(&ok1.id)
    .fetch_one(&admin)
    .await
    .unwrap();
    assert_eq!((repo.as_str(), rid.as_str()), ("o/r", reviewer.as_str()));
    assert_eq!(lid.as_deref(), Some(rl.lease_id.as_str()));
    let now = |head: &'static str, diff: &'static str, merger: &'static str| Now {
        head,
        diff_id: diff,
        base_ref: "main",
        merger,
        author: None,
    };
    let d1s: &'static str = Box::leak(d1.clone().into_boxed_str());
    let builder_s: &'static str = Box::leak(builder.clone().into_boxed_str());
    let reviewer_s: &'static str = Box::leak(reviewer.clone().into_boxed_str());
    let l = latest(&admin, "o/r", 7, "security").await.unwrap();
    assert_eq!(
        standing(l.as_ref(), now(H1, "", builder_s)),
        Standing::Pass {
            id: ok1.id.clone(),
            by: Match::Head
        }
    );
    assert_eq!(
        standing(l.as_ref(), now(H2, d1s, builder_s)),
        Standing::Pass {
            id: ok1.id.clone(),
            by: Match::DiffId
        }
    );
    assert_eq!(
        standing(l.as_ref(), now(H2, "", builder_s)),
        Standing::Missing("stale")
    );
    assert_eq!(
        standing(l.as_ref(), now(H1, d1s, reviewer_s)),
        Standing::Missing("self_review"),
        "검토자가 머지를 부르면 게이트는 없는 것이다"
    );
    // 다른 PR·다른 게이트에는 닿지 않는다.
    assert!(
        latest(&admin, "o/r", 8, "security")
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        latest(&admin, "o/r", 7, "designer")
            .await
            .unwrap()
            .is_none()
    );

    // 나중에 막음이 오면 앞선 OK 는 죽는다 — 같은 head 여도.
    record(
        &admin,
        &gates,
        &reviewer,
        &op,
        &rl.lease_id,
        &rl.token,
        &input("o/r", 7, "block", H2, &d1),
    )
    .await
    .unwrap()
    .expect("recorded");
    let l = latest(&admin, "o/r", 7, "security").await.unwrap();
    assert_eq!(
        standing(l.as_ref(), now(H1, d1s, builder_s)),
        Standing::Missing("blocked")
    );
    // 다시 OK 가 오면 그 줄이 센다.
    let ok2 = record(
        &admin,
        &gates,
        &reviewer,
        &op,
        &rl.lease_id,
        &rl.token,
        &input("o/r", 7, "ok", H2, ""),
    )
    .await
    .unwrap()
    .expect("recorded");
    let l = latest(&admin, "o/r", 7, "security").await.unwrap();
    assert_eq!(
        standing(l.as_ref(), now(H2, "", builder_s)),
        Standing::Pass {
            id: ok2.id.clone(),
            by: Match::Head
        }
    );
    assert_eq!(
        standing(l.as_ref(), now(H1, d1s, builder_s)),
        Standing::Missing("stale"),
        "빈 diffId 로 적힌 OK 는 head 가 같을 때만 이어진다"
    );
    assert_eq!(rows(&admin).await, 3, "덧쌓는다");

    // 고치기·지우기는 안 된다(표 주인이어도).
    let up = sqlx::query("update review_verdict set verdict = 'ok' where verdict = 'block'")
        .execute(&admin)
        .await;
    assert!(up.is_err(), "update 는 막힌다");
    let del = sqlx::query("delete from review_verdict")
        .execute(&admin)
        .await;
    assert!(del.is_err(), "delete 는 막힌다");
    assert_eq!(rows(&admin).await, 3);

    // 기한(7일)이 지난 OK 는 없는 것이다.
    sqlx::query(
        "insert into review_verdict(repo, pr_number, head_sha, diff_id, base_ref, base_sha, gate, verdict, reviewer_id, created_at) \
         values ('o/r', 9, $1, '', 'main', $2, 'security', 'ok', $3::uuid, now() - interval '8 days')",
    )
    .bind(H1)
    .bind(BASE)
    .bind(&reviewer)
    .execute(&admin)
    .await
    .unwrap();
    let l = latest(&admin, "o/r", 9, "security").await.unwrap();
    assert_eq!(
        standing(l.as_ref(), now(H1, "", builder_s)),
        Standing::Missing("expired")
    );

    // 감사 줄에는 id·번호·게이트·판정·head 만 있다.
    let details: Vec<(String, serde_json::Value)> = sqlx::query_as(
        "select action, detail from audit_log where action like 'review.verdict.%' order by at",
    )
    .fetch_all(&admin)
    .await
    .unwrap();
    let recorded: Vec<_> = details
        .iter()
        .filter(|(a, _)| a == "review.verdict.recorded")
        .collect();
    let denied: Vec<_> = details
        .iter()
        .filter(|(a, _)| a == "review.verdict.denied")
        .collect();
    assert_eq!((recorded.len(), denied.len()), (3, 8));
    for (_, d) in &recorded {
        let mut keys: Vec<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "gate",
                "hasDiffId",
                "head",
                "number",
                "verdict",
                "verdictId"
            ]
        );
    }
    for (_, d) in &denied {
        let mut keys: Vec<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["code", "gate", "number"]);
    }
}
