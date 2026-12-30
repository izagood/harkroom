//! 승인을 쓰는 자리와 「이미 허가됨」을 답하는 자리가 같은 조건으로 도는지 진입점(머지 판정·도구 규칙·명령 승인·허가 요청)으로 본다.
//! 스위치 `HARKROOM_DECIDE_STAGE` 를 켠 것과 끈 것 둘 다. 명령 승인을 쓰는 문장은 `HARKROOM_TEST_WRITE_DATABASE_URL`(그 칸만 가진
//! 쓰기 역할)로 돈다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::body::{Body, to_bytes};
use axum::extract::{RawQuery, Request, State};
use harkroom_server::auth::{Account, Auth, Operator, RequireAccount, Via};
use harkroom_server::core::command_match::{MatchState, match_route};
use harkroom_server::core::command_request_state::{StateState, state_route};
use harkroom_server::core::grant_reads::tool_allows;
use harkroom_server::core::mcp::permission_request::accept;
use harkroom_server::core::merge_checks::decide_with_all_pools;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::permission_command::{Digest, Header};
use harkroom_server::core::{approval_line, decide_stage, grant_key, switches};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

const RULE: &str = "Bash(git status:*)";
const CMD: &str = "kubectl --kubeconfig /k/config --context c1 get pods";
const FILE: &str = "/k/config";
const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";

struct Env {
    pool: PgPool,
    write: PgPool,
    alice: String,
    bob: String,
    agent: String,
    ch: String,
    op: String,
    /// bob 이 연 스레드의 머리.
    root: String,
    /// 그 머리에서 bob 이 맡긴 위임장(주인은 alice).
    mandate: String,
}

struct Turn {
    lease: String,
    token: String,
    cause: String,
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

const MSG: &str = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text";

async fn env() -> Option<Env> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => pool.clone(),
    };
    const HUMAN: &str = "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text";
    let alice = one(&pool, HUMAN, &["au_alice"]).await;
    let bob = one(&pool, HUMAN, &["au_bob"]).await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('au_agent', 'a', 'agent') returning id::text",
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
        "insert into channel(name, kind) values ('au-c', 'standard') returning id::text",
        &[],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'au-op', 'au-h') returning id::text",
        &[&alice],
    )
    .await;
    let root = one(&pool, MSG, &[&ch, &bob]).await;
    let mandate = one(
        &pool,
        "insert into mandate(owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
         values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid) returning id::text",
        &[&alice, &bob, &root, &ch],
    )
    .await;
    let none = Vec::<String>::new();
    assert_eq!(decide_stage::check(&pool, &pool).await.unwrap(), none);
    let e = Env {
        pool,
        write,
        alice,
        bob,
        agent,
        ch,
        op,
        root,
        mandate,
    };
    e.switch("HARKROOM_DECIDE_STAGE", "on").await;
    Some(e)
}

impl Env {
    async fn switch(&self, key: &str, v: &str) {
        exec(
            &self.pool,
            "insert into switch_value (key, scope, value) values ($1, 'all', $2) \
             on conflict (key, scope) do update set value = excluded.value",
            &[key, v],
        )
        .await;
        switches::reload(&self.pool).await.unwrap();
    }

    async fn bob_stage(&self, stage: &str) {
        exec(
            &self.pool,
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage) values ($1::uuid, 'person', $2::uuid, $3::int) \
             on conflict (agent_id, subject_kind, subject_id, channel_id) where revoked_at is null do update set stage = excluded.stage",
            &[&self.agent, &self.bob, stage],
        )
        .await;
    }

    async fn invoke_scope(&self, scope: &str) {
        exec(
            &self.pool,
            "update agent_config set invoke_scope = $2 where account_id = $1::uuid",
            &[&self.agent, scope],
        )
        .await;
    }

    /// `principal` 이 시킨 살아 있는 턴. 비면 모름. 위임장은 스레드의 것을 이어받는다.
    async fn turn(&self, principal: &str) -> Turn {
        let cause = one(&self.pool, MSG, &[&self.ch, &self.alice]).await;
        let token = format!("tok-{cause}");
        let lease = one(
            &self.pool,
            "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                            expires_at, principal_account_id, mandate_id) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, \
                     now() + interval '1 hour', nullif($7, '')::uuid, $8::uuid) returning id::text",
            &[
                &token,
                &self.agent,
                &self.op,
                &cause,
                &self.ch,
                &self.root,
                principal,
                &self.mandate,
            ],
        )
        .await;
        Turn {
            lease,
            token,
            cause,
        }
    }

    /// 위임장의 줄을 이것 하나로 바꾼다.
    async fn line(&self, by: &str, cap: &str, limits: Value) {
        exec(
            &self.pool,
            "delete from mandate_line where mandate_id = $1::uuid",
            &[&self.mandate],
        )
        .await;
        let scope = if cap == "tool" {
            RULE
        } else {
            "repo:acme/widgets"
        };
        exec(
            &self.pool,
            "insert into mandate_line(mandate_id, cap, scope, limits, granted_by, via) \
             values ($1::uuid, $2, $3, $4::jsonb, $5::uuid, 'button')",
            &[&self.mandate, cap, scope, &limits.to_string(), by],
        )
        .await;
    }

    fn who(&self) -> RequireAccount {
        let me = Account {
            id: self.agent.clone(),
            handle: "au_agent".into(),
            display_name: "a".into(),
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "online".into(),
            status_text: None,
            avatar_attachment_id: None,
        };
        let auth = Auth {
            account: Some(me.clone()),
            operator: Some(Operator {
                id: self.op.clone(),
                owner_account_id: self.alice.clone(),
                name: "au-op".into(),
            }),
            credential_hash: None,
            via: Some(Via::Operator),
        };
        RequireAccount(me, auth)
    }

    /// 머지 판정(`merge-checks`)이 이 턴에 허락하나.
    async fn merge(&self, t: &Turn) -> bool {
        let o = json!({ "leaseId": t.lease, "token": t.token, "repo": "acme/widgets", "number": 7, "headSha": HEAD });
        let r = decide_with_all_pools(&self.pool, &self.agent, &self.op, &o)
            .await
            .unwrap()
            .expect("answered");
        r.status() == 200
    }

    /// 이 턴에 싣는 도구 규칙(`GET /agent/tool-allows`)에 줄이 있나.
    async fn tool(&self, t: &Turn) -> bool {
        let q = format!("channelId={}&cause={}", self.ch, t.cause);
        let st = State(Arc::new(self.pool.clone()));
        let v = body(tool_allows(st, self.who(), RawQuery(Some(q))).await).await;
        assert_eq!(v["rules"], v["reach"]);
        v["rules"] == json!([RULE])
    }

    /// 명령 승인 줄 — `lease` 가 비면 스레드의 1시간 승인, 있으면 그 임대의 1회 승인. 요청 id 를 돌려준다.
    async fn command_grant(&self, by: &str, lease: &str, mode: &str) -> String {
        exec(
            &self.pool,
            "delete from command_grant where agent_id = $1::uuid",
            &[&self.agent],
        )
        .await;
        let card = one(&self.pool, MSG, &[&self.ch, &self.agent]).await;
        let req = one(
            &self.pool,
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at, status, \
                                            origin_lease_id, card_message_id, grant_mode) \
             values ($1::uuid, 'command', $2, 'r', $3::uuid, $4::uuid, now() + interval '1 hour', 'granted', \
                     nullif($5, '')::uuid, $6::uuid, $7) returning id::text",
            &[&self.agent, CMD, &self.ch, &self.root, lease, &card, mode],
        )
        .await;
        exec(
            &self.pool,
            "insert into command_grant(agent_id, channel_id, thread_root_id, command, single_use, expires_at, granted_by, request_id, \
                                       file_digests, lease_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, $5 = 'once', now() + interval '1 hour', $6::uuid, $7::uuid, $8::jsonb, \
                     nullif($9, '')::uuid)",
            &[
                &self.agent,
                &self.ch,
                &self.root,
                CMD,
                mode,
                by,
                &req,
                &json!([{ "path": FILE, "sha256": sha('a') }]).to_string(),
                lease,
            ],
        )
        .await;
        req
    }

    /// 카드의 답을 기다리는 길(`POST /agent/command-requests/state`).
    async fn state(&self, t: &Turn, request: &str) -> String {
        let st = Arc::new(StateState {
            read: self.pool.clone(),
            write: self.write.clone(),
        });
        let b = json!({ "leaseId": t.lease, "token": t.token, "requestId": request, "command": CMD,
            "files": [{ "path": FILE, "sha256": sha('a') }] });
        let v = body(state_route(State(st), self.who(), req(b)).await).await;
        v["state"].as_str().unwrap().to_owned()
    }

    /// 명령을 쓰는 길(`POST /agent/command-grants/match`).
    async fn check(&self, t: &Turn) -> bool {
        let st = Arc::new(MatchState {
            read: self.pool.clone(),
            write: self.write.clone(),
        });
        let b = json!({ "leaseId": t.lease, "token": t.token, "command": CMD, "cwd": "/w",
            "files": [{ "path": FILE, "sha256": sha('a') }] });
        let v = body(match_route(State(st), self.who(), req(b)).await).await;
        v["allow"].as_bool().unwrap()
    }

    /// 허가를 청했을 때 「이미 허가됨」인가. 카드가 서면 기다리는 요청을 지워 다음 물음에 남기지 않는다.
    async fn already(&self, t: &Turn, kind: &str, digest: char) -> bool {
        let st = PostState {
            read: self.pool.clone(),
            write: self.pool.clone(),
            implicit_ok: true,
        };
        let mut args =
            json!({ "kind": kind, "reason": "r", "channelId": self.ch, "threadRootId": self.root });
        match kind {
            "command" => args["command"] = json!(CMD),
            "tool" => args["rule"] = json!(RULE),
            _ => args["repo"] = json!("acme/widgets"),
        }
        let files = Header::Digests(vec![Digest {
            path: FILE.into(),
            sha256: sha(digest),
            size: 1,
            preview: None,
        }]);
        let RequireAccount(me, _) = self.who();
        let who = (Some(t.cause.as_str()), None, Some(self.op.as_str()));
        let r = accept(&self.pool, Some(&st), &me, &args, who, &files, None)
            .await
            .expect("answered");
        let v: Value = serde_json::from_str(&r).unwrap();
        let v: Value = serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap();
        let already = v["alreadyGranted"] == json!(true);
        assert!(already || v["requestId"].is_string(), "{v}");
        exec(
            &self.pool,
            "delete from permission_request where agent_id = $1::uuid and status = 'pending'",
            &[&self.agent],
        )
        .await;
        already
    }

    /// 7일 허가 줄을 이것 하나로 바꾼다. `principal` 이 비면 표지 값.
    async fn week(&self, by: &str, cap: &str, principal: &str) {
        exec(
            &self.pool,
            "delete from account_grant where account_id = $1::uuid",
            &[&self.agent],
        )
        .await;
        let scope = if cap == "tool.allow" {
            format!("tool:{}:{RULE}", self.ch)
        } else {
            "repo:acme/widgets".into()
        };
        let who = if principal.is_empty() {
            grant_key::UNSET
        } else {
            principal
        };
        exec(
            &self.pool,
            "insert into account_grant(account_id, capability, scope, granted_by, expires_at, principal_id) \
             values ($1::uuid, $2, $3, $4::uuid, now() + interval '7 days', $5::uuid)",
            &[&self.agent, cap, &scope, by, who],
        )
        .await;
    }
}

fn req(b: Value) -> Request {
    Request::builder()
        .method("POST")
        .header("content-type", "application/json")
        .body(Body::from(b.to_string()))
        .unwrap()
}

async fn body(r: axum::response::Response) -> Value {
    assert_eq!(r.status(), 200);
    serde_json::from_slice(&to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap()
}

fn sha(c: char) -> String {
    c.to_string().repeat(64)
}

#[tokio::test]
async fn a_merge_line_follows_the_asker() {
    let Some(e) = env().await else { return };
    let (a, b, unknown) = (
        e.turn(&e.alice).await,
        e.turn(&e.bob).await,
        e.turn("").await,
    );
    for (stage, bobs) in [("2", false), ("3", true)] {
        e.bob_stage(stage).await;
        e.line(&e.bob, "merge", json!({})).await;
        assert_eq!(e.merge(&b).await, bobs, "stage {stage}");
        assert!(!e.merge(&a).await, "stage {stage}");
        assert!(!e.merge(&unknown).await, "stage {stage}");
        e.line(&e.alice, "merge", json!({})).await;
        for t in [&a, &b, &unknown] {
            assert!(e.merge(t).await, "owner's line, stage {stage}");
        }
    }
    e.switch("HARKROOM_DECIDE_STAGE", "off").await;
    e.line(&e.bob, "merge", json!({})).await;
    assert!(e.merge(&a).await && e.merge(&b).await);
}

#[tokio::test]
async fn a_tool_line_follows_the_asker() {
    let Some(e) = env().await else { return };
    let (a, b, unknown) = (
        e.turn(&e.alice).await,
        e.turn(&e.bob).await,
        e.turn("").await,
    );
    for (stage, bobs) in [("2", false), ("3", true)] {
        e.bob_stage(stage).await;
        e.line(&e.bob, "tool", json!({})).await;
        assert_eq!(e.tool(&b).await, bobs, "stage {stage}");
        assert!(!e.tool(&a).await, "stage {stage}");
        assert!(!e.tool(&unknown).await, "stage {stage}");
        e.line(&e.alice, "tool", json!({})).await;
        for t in [&a, &b, &unknown] {
            assert!(e.tool(t).await, "owner's line, stage {stage}");
        }
    }
    e.switch("HARKROOM_DECIDE_STAGE", "off").await;
    e.line(&e.bob, "tool", json!({})).await;
    assert!(e.tool(&a).await && e.tool(&b).await);
}

#[tokio::test]
async fn a_line_for_one_turn_needs_the_one_time_stage() {
    let Some(e) = env().await else { return };
    let (a, b) = (e.turn(&e.alice).await, e.turn(&e.bob).await);
    for (stage, works) in [("1", false), ("2", true), ("3", true)] {
        e.bob_stage(stage).await;
        e.line(&e.bob, "tool", json!({ "turnCause": b.cause }))
            .await;
        assert_eq!(e.tool(&b).await, works, "stage {stage}");
        assert!(!e.tool(&a).await);
        e.line(&e.bob, "tool", json!({ "turnCause": a.cause }))
            .await;
        assert!(!e.tool(&a).await && !e.tool(&b).await, "stage {stage}");
    }
}

#[tokio::test]
async fn a_waited_answer_is_checked_when_used() {
    let Some(e) = env().await else { return };
    let (a, b) = (e.turn(&e.alice).await, e.turn(&e.bob).await);
    for (stage, bobs) in [("1", "used"), ("2", "granted")] {
        e.bob_stage(stage).await;
        let r = e.command_grant(&e.bob, &b.lease, "once").await;
        assert_eq!(e.state(&b, &r).await, bobs, "stage {stage}");
        let r = e.command_grant(&e.bob, &a.lease, "once").await;
        assert_eq!(e.state(&a, &r).await, "used", "stage {stage}");
        for t in [&a, &b] {
            let r = e.command_grant(&e.alice, &t.lease, "once").await;
            assert_eq!(e.state(t, &r).await, "granted", "owner's, stage {stage}");
            assert_eq!(e.state(t, &r).await, "used");
        }
    }
    e.switch("HARKROOM_DECIDE_STAGE", "off").await;
    for (scope, bobs) in [("community", "granted"), ("owner", "used")] {
        e.invoke_scope(scope).await;
        let r = e.command_grant(&e.bob, &b.lease, "once").await;
        assert_eq!(e.state(&b, &r).await, bobs, "{scope}");
    }
}

/// 「이미 허가됨」이면 바로 쓸 수 있어야 한다.
#[tokio::test]
async fn already_granted_means_the_command_can_be_used() {
    let Some(e) = env().await else { return };
    let (a, b) = (e.turn(&e.alice).await, e.turn(&e.bob).await);
    let same = async |t: &Turn, want: bool, at: &str| {
        assert_eq!(e.already(t, "command", 'a').await, want, "{at}");
        assert_eq!(e.check(t).await, want, "{at}");
    };
    for (stage, bobs) in [("2", false), ("3", true)] {
        e.bob_stage(stage).await;
        e.command_grant(&e.bob, "", "hour").await;
        same(&b, bobs, stage).await;
        same(&a, false, stage).await;
        e.command_grant(&e.alice, "", "hour").await;
        same(&a, true, stage).await;
        same(&b, true, stage).await;
    }
    e.switch("HARKROOM_DECIDE_STAGE", "off").await;
    for (scope, bobs) in [("community", true), ("owner", false)] {
        e.invoke_scope(scope).await;
        e.command_grant(&e.bob, "", "hour").await;
        same(&b, bobs, scope).await;
    }
}

#[tokio::test]
async fn already_granted_compares_the_files() {
    let Some(e) = env().await else { return };
    let t = e.turn(&e.alice).await;
    e.command_grant(&e.alice, "", "hour").await;
    assert!(e.already(&t, "command", 'a').await);
    assert!(!e.already(&t, "command", 'b').await);
}

#[tokio::test]
async fn already_granted_means_the_seven_day_rule_is_carried() {
    let Some(e) = env().await else { return };
    let (a, b) = (e.turn(&e.alice).await, e.turn(&e.bob).await);
    let same = async |t: &Turn, want: bool, at: &str| {
        assert_eq!(e.already(t, "tool", 'a').await, want, "{at}");
        assert_eq!(e.tool(t).await, want, "{at}");
    };
    // 시킨 사람별로 가르지 않으면 소유자의 줄만 통한다.
    e.bob_stage("3").await;
    e.week(&e.bob, "tool.allow", "").await;
    same(&b, false, "no key").await;
    e.week(&e.alice, "tool.allow", "").await;
    same(&b, true, "no key, owner").await;
    e.week(&e.bob, "repo.merge", "").await;
    assert!(!e.already(&b, "merge", 'a').await);
    e.week(&e.alice, "repo.merge", "").await;
    assert!(e.already(&b, "merge", 'a').await);
    // 가르면 그 사람의 줄.
    assert!(grant_key::check(&e.pool, &e.pool).await.unwrap().is_empty());
    e.switch("HARKROOM_GRANT_PRINCIPAL", "on").await;
    for (stage, bobs) in [("2", false), ("3", true)] {
        e.bob_stage(stage).await;
        e.week(&e.bob, "tool.allow", &e.bob).await;
        same(&b, bobs, stage).await;
        same(&a, false, stage).await;
        e.week(&e.alice, "tool.allow", &e.bob).await;
        same(&b, true, stage).await;
    }
}

/// 단계로 정하지 않을 때도 준 사람이 지금 정할 수 있어야 한다.
#[tokio::test]
async fn already_granted_checks_the_giver_without_stages() {
    let Some(e) = env().await else { return };
    e.switch("HARKROOM_DECIDE_STAGE", "off").await;
    let b = e.turn(&e.bob).await;
    for (scope, want) in [("community", true), ("owner", false)] {
        e.invoke_scope(scope).await;
        e.week(&e.bob, "tool.allow", "").await;
        assert_eq!(e.already(&b, "tool", 'a').await, want, "{scope}");
        assert_eq!(e.tool(&b).await, want, "{scope}");
        e.week(&e.bob, "repo.merge", "").await;
        assert_eq!(e.already(&b, "merge", 'a').await, want, "{scope}");
    }
}

/// 이번 실행 승인 — 카드의 답으로 깨어난 턴에서, 준 사람의 조건도 함께 본다.
#[tokio::test]
async fn a_turn_approval_keeps_the_stage_check() {
    let Some(e) = env().await else { return };
    assert!(approval_line::check_turn(&e.pool).await.unwrap().is_empty());
    e.switch("HARKROOM_JUDGE", "on").await;
    assert!(approval_line::turn_on(&e.agent));
    let asked = e.turn(&e.bob).await;
    for (stage, bobs) in [("1", false), ("2", true), ("3", true)] {
        e.bob_stage(stage).await;
        for (by, who, want) in [
            (&e.bob, &e.bob, bobs),
            (&e.bob, &e.alice, false),
            (&e.alice, &e.bob, true),
        ] {
            let t = e.turn(who).await;
            let r = e.command_grant(by, &asked.lease, "turn").await;
            assert!(!e.check(&t).await, "다른 턴");
            exec(
                &e.pool,
                "update secret_turn_lease set cause_message_id = (select card_message_id from permission_request where id = $2::uuid) \
                  where id = $1::uuid",
                &[&t.lease, &r],
            )
            .await;
            assert_eq!(e.check(&t).await, want, "stage {stage}");
            assert_eq!(e.check(&t).await, want, "그 턴 동안");
        }
    }
}

/// 머지 판정과 함께 온 PR 의 사실은 적기만 한다 — 칸이 없거나(옛 오퍼레이터) 모양이 틀려도, 다 맞아도, 기록이 꺼져 있어도 답은 같다.
#[tokio::test]
async fn pr_facts_are_recorded_and_never_change_the_answer() {
    use axum::extract::ConnectInfo;
    use harkroom_server::core::merge_checks::{ChecksState, checks_route};
    use harkroom_server::core::merge_pr_facts;
    let Some(e) = env().await else { return };
    let st = Arc::new(ChecksState {
        deny: Some(e.pool.clone()),
        allow: Some(e.pool.clone()),
        card: Some(e.pool.clone()),
        approve: None,
        mandate: true,
        enforce: true,
    });
    let ask = async |t: &Turn, facts: Option<&Value>| {
        let mut o = json!({ "leaseId": t.lease, "token": t.token, "repo": "Acme/widgets", "number": 7, "headSha": HEAD });
        if let Some(f) = facts {
            o["prFacts"] = f.clone();
        }
        let req = Request::builder()
            .method("POST")
            .uri("/agent/merge-checks")
            .header("content-type", "application/json")
            .body(Body::from(o.to_string()))
            .unwrap();
        let peer = ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 1)));
        let r = checks_route(State(st.clone()), e.who(), peer, req).await;
        let status = r.status().as_u16();
        let v: Value =
            serde_json::from_slice(&to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap();
        (status, v["error"]["code"].clone(), v["grantedBy"].clone())
    };
    let rows = async |t: &Turn| -> Vec<Value> {
        sqlx::query_scalar(
            "select to_jsonb(f) - 'seen_at' from merge_pr_facts f where lease_id = $1::uuid",
        )
        .bind(&t.lease)
        .fetch_all(&e.pool)
        .await
        .unwrap()
    };
    // 적기는 요청 밖에서 돈다 — `allowed` 가 그 값인 줄이 설 때까지 기다린다.
    let row = async |t: &Turn, allowed: bool| -> Value {
        for _ in 0..200 {
            if let Some(r) = rows(t).await.pop()
                && r["allowed"] == allowed
            {
                return r;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("not recorded");
    };
    let good = json!({
        "baseRef": "main", "baseSha": "b".repeat(40),
        "files": [{"path": "src/a.rs", "change": "MODIFIED"}], "filesTotal": 120,
        "checks": [{"kind": "run", "name": "ci", "conclusion": "FAILURE"}], "checksTotal": 1,
    });
    let mut bad = good.clone();
    bad["files"] = json!("x");
    let (off, old, broken, sent) = (
        e.turn(&e.alice).await,
        e.turn(&e.alice).await,
        e.turn(&e.alice).await,
        e.turn(&e.alice).await,
    );

    // 꺼져 있을 때의 답이 기준이다.
    let denied = ask(&off, Some(&good)).await;
    assert_eq!(denied.0, 403, "{denied:?}");
    e.line(&e.alice, "merge", json!({})).await;
    let allowed = ask(&off, Some(&good)).await;
    assert_eq!(allowed.0, 200, "{allowed:?}");
    exec(
        &e.pool,
        "delete from mandate_line where mandate_id = $1::uuid",
        &[&e.mandate],
    )
    .await;

    let missing = harkroom_server::write::missing_in(&e.write, merge_pr_facts::PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    merge_pr_facts::enable(e.write.clone());
    let cases = [(&old, None), (&broken, Some(&bad)), (&sent, Some(&good))];
    for (t, f) in cases {
        assert_eq!(ask(t, f).await, denied);
    }
    let r = row(&sent, false).await;
    assert_eq!(
        r,
        json!({
            "lease_id": sent.lease, "agent_account_id": e.agent, "operator_id": e.op,
            "scope": "repo:acme/widgets", "pr_number": 7, "head_sha": HEAD,
            "base_ref": "main", "base_sha": "b".repeat(40),
            "files": good["files"], "files_total": 120,
            "checks": [{"kind": "run", "name": "ci", "workflow": null, "app": null, "event": null,
                        "status": null, "conclusion": "FAILURE", "startedAt": null}],
            "checks_total": 1, "allowed": false,
        })
    );
    // 실패한 체크가 적혀 있어도 허락은 그대로다. 같은 임대의 줄은 하나이고 마지막 답을 적는다.
    e.line(&e.alice, "merge", json!({})).await;
    for (t, f) in cases {
        assert_eq!(ask(t, f).await, allowed);
    }
    row(&sent, true).await;
    assert_eq!(rows(&sent).await.len(), 1);
    for t in [&off, &old, &broken] {
        assert!(rows(t).await.is_empty());
    }

    // 끝난 임대·남의 오퍼레이터의 것은 적지 않는다.
    let o = json!({ "leaseId": old.lease, "token": old.token, "repo": "acme/widgets", "number": 7, "headSha": HEAD, "prFacts": good });
    let record = async |op: &str| {
        merge_pr_facts::record(&e.write, &e.agent, op, &o, true)
            .await
            .unwrap()
    };
    assert!(!record(&e.alice).await);
    exec(
        &e.pool,
        "update secret_turn_lease set ended_at = now() where id = $1::uuid",
        &[&old.lease],
    )
    .await;
    assert!(!record(&e.op).await);
    assert!(rows(&old).await.is_empty());
}
