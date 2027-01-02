//! 실행 직전의 명령 판정(`core/command_judge.rs`)을 실제 Postgres 로 본다. 승인을 쓰는 문장은 `HARKROOM_TEST_WRITE_DATABASE_URL`(그 칸만 가진
//! 쓰기 역할)로 돈다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use base64::Engine;
use harkroom_server::auth::{Account, Auth, Operator, RequireAccount, Via};
use harkroom_server::core::command_judge::{JudgeState, judge_route};
use harkroom_server::core::command_match::{MatchState, match_route};
use harkroom_server::core::mcp::permission_request::accept;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::permission_command::{Digest, Header};
use harkroom_server::core::{approval_line, grant_place, switches, tool_work_judge};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

const KUBE: &str = "kubectl --kubeconfig /k/config --context c1 get pods";

struct Env {
    pool: PgPool,
    write: PgPool,
    owner: String,
    agent: String,
    ch: String,
    op: String,
    root: String,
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

const MSG: &str = "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text";

/// `ready` 면 기동 때 하는 권한 확인과 일로 찾는 도구 판정까지 켠다.
async fn env(ready: bool) -> Option<Env> {
    let e = bare().await?;
    if ready {
        e.confirm().await;
        tool_work_judge::enable(e.pool.clone());
    }
    Some(e)
}

async fn bare() -> Option<Env> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let owner = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ('cj_owner', 'o', 'human', 'cj_owner') returning id::text",
        &[],
    )
    .await;
    let agent = one(
        &pool,
        "insert into account(handle, display_name, kind) values ('cj_agent', 'a', 'agent') returning id::text",
        &[],
    )
    .await;
    one(
        &pool,
        "insert into agent_config(account_id, owner_account_id, invoke_scope) values ($1::uuid, $2::uuid, 'owner') returning account_id::text",
        &[&agent, &owner],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind) values ('cj-c', 'standard') returning id::text",
        &[],
    )
    .await;
    let op = one(
        &pool,
        "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'cj-op', 'cj-h') returning id::text",
        &[&owner],
    )
    .await;
    let root = one(&pool, MSG, &[&ch, &owner]).await;
    let e = Env {
        pool,
        write,
        owner,
        agent,
        ch,
        op,
        root,
    };
    e.switch("on").await;
    Some(e)
}

fn place(path: &str) -> String {
    let v = json!({ "repo": "acme/app", "path": path });
    base64::engine::general_purpose::STANDARD.encode(v.to_string())
}

fn sha(c: char) -> String {
    c.to_string().repeat(64)
}

impl Env {
    async fn confirm(&self) {
        let none = Vec::<String>::new();
        assert_eq!(approval_line::check_turn(&self.write).await.unwrap(), none);
        let missing = grant_place::prepare(&self.pool, &self.pool).await.unwrap();
        assert_eq!(missing, none);
    }

    async fn switch(&self, v: &str) {
        sqlx::query(
            "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
        )
        .bind(v)
        .execute(&self.pool)
        .await
        .unwrap();
        switches::reload(&self.pool).await.unwrap();
    }

    /// 살아 있는 턴. `person` 이면 사람에게서 이어졌다.
    async fn turn(&self, person: bool) -> Turn {
        let cause = one(&self.pool, MSG, &[&self.ch, &self.owner]).await;
        let token = format!("tok-{cause}");
        let lease = one(
            &self.pool,
            "insert into secret_turn_lease (token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                                            expires_at, shadow_principal_id, shadow_principal_branch) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $6::uuid, \
                     now() + interval '1 hour', nullif($7, '')::uuid, case when $7 <> '' then 'human' end) returning id::text",
            &[
                &token,
                &self.agent,
                &self.op,
                &cause,
                &self.ch,
                &self.root,
                if person { &self.owner } else { "" },
            ],
        )
        .await;
        Turn {
            lease,
            token,
            cause,
        }
    }

    /// 1회(`once`)·한 시간(`hour`)·이번 실행(`turn`, 그 턴에 묶임) 승인. 승인 id 를 돌려준다.
    async fn given(&self, command: &str, term: &str, t: &Turn, files: &Value) -> String {
        let noted = json!([{ "path": "/w/Makefile", "sha256": sha('a') }]).to_string();
        let lease = if term == "turn" { t.lease.as_str() } else { "" };
        let req = one(
            &self.pool,
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at, status, noted_digests) \
             values ($1::uuid, 'command', $2, 'r', $3::uuid, $4::uuid, now() + interval '1 hour', 'granted', $5::jsonb) returning id::text",
            &[&self.agent, command, &self.ch, &self.root, &noted],
        )
        .await;
        one(
            &self.pool,
            "insert into command_grant(agent_id, channel_id, thread_root_id, command, single_use, expires_at, granted_by, request_id, \
                                       file_digests, lease_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, $5 = 'once', now() + interval '1 hour', $6::uuid, $7::uuid, $8::jsonb, \
                     nullif($9, '')::uuid) returning id::text",
            &[
                &self.agent,
                &self.ch,
                &self.root,
                command,
                term,
                &self.owner,
                &req,
                &files.to_string(),
                lease,
            ],
        )
        .await
    }

    /// 7일 허가. `path` 가 비면 위치 없는 줄.
    async fn week(&self, rule: &str, path: &str) -> String {
        one(
            &self.pool,
            "insert into account_grant(account_id, capability, scope, granted_by, expires_at, repo, repo_path) \
             values ($1::uuid, 'tool.allow', $2, $3::uuid, now() + interval '6 days', case when $4 <> '' then 'acme/app' else '' end, $4) \
             returning id::text",
            &[
                &self.agent,
                &format!("tool:{}:{rule}", self.ch),
                &self.owner,
                path,
            ],
        )
        .await
    }

    async fn clear(&self) {
        for sql in [
            "delete from command_grant where agent_id = $1::uuid",
            "delete from account_grant where account_id = $1::uuid",
        ] {
            sqlx::query(sql)
                .bind(&self.agent)
                .execute(&self.pool)
                .await
                .unwrap();
        }
    }

    async fn uses(&self, grant: &str) -> i32 {
        sqlx::query_scalar("select use_count::int4 from command_grant where id = $1::uuid")
            .bind(grant)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    fn me(&self) -> Account {
        Account {
            id: self.agent.clone(),
            handle: "cj_agent".into(),
            display_name: "a".into(),
            kind: "agent".into(),
            is_admin: false,
            role: "member".into(),
            status: "online".into(),
            status_text: None,
            avatar_attachment_id: None,
        }
    }

    fn who(&self) -> (Account, Auth) {
        let me = self.me();
        let auth = Auth {
            account: Some(me.clone()),
            operator: Some(Operator {
                id: self.op.clone(),
                owner_account_id: self.owner.clone(),
                name: "cj-op".into(),
            }),
            credential_hash: None,
            via: Some(Via::Operator),
        };
        (me, auth)
    }

    /// 이 턴의 위임장.
    async fn mandate(&self, t: &Turn) -> String {
        let id = one(
            &self.pool,
            "insert into mandate(owner_account_id, delegator_account_id, root_message_id, channel_id, thread_root_id) \
             values ($1::uuid, $1::uuid, $2::uuid, $3::uuid, $2::uuid) returning id::text",
            &[&self.owner, &self.root, &self.ch],
        )
        .await;
        one(
            &self.pool,
            "update secret_turn_lease set mandate_id = $2::uuid where id = $1::uuid returning id::text",
            &[&t.lease, &id],
        )
        .await;
        id
    }

    /// 승인 `grant` 의 요청에 청한 위치를 적는다.
    async fn asked_at(&self, grant: &str, path: &str) {
        sqlx::query(
            "update permission_request set repo = 'acme/app', repo_path = $2 \
             where id = (select request_id from command_grant where id = $1::uuid)",
        )
        .bind(grant)
        .bind(path)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// 옛 입구(`match`)가 여는가.
    async fn old_match(&self, t: &Turn, command: &str, files: &Value, at: Option<&str>) -> bool {
        let b = json!({ "leaseId": t.lease, "token": t.token, "command": command, "cwd": "/w", "files": files });
        let mut r = Request::builder()
            .method("POST")
            .header("content-type", "application/json");
        if let Some(p) = at {
            r = r.header(grant_place::PLACE_HEADER, place(p));
        }
        let (me, auth) = self.who();
        let st = Arc::new(MatchState {
            read: self.pool.clone(),
            write: self.write.clone(),
        });
        let req = r.body(Body::from(b.to_string())).unwrap();
        let r = match_route(State(st), RequireAccount(me, auth), req).await;
        let v: Value =
            serde_json::from_slice(&to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap();
        v["allow"].as_bool().unwrap()
    }

    /// 에이전트가 명령 카드를 청한다.
    async fn request(&self, t: &Turn, command: &str, files: &Value, at: Option<&str>) -> Value {
        let st = PostState {
            read: self.pool.clone(),
            write: self.pool.clone(),
            implicit_ok: true,
        };
        let args = json!({ "kind": "command", "command": command, "reason": "r", "channelId": self.ch,
            "threadRootId": self.root });
        let files = files.as_array().unwrap().iter().map(|f| Digest {
            path: f["path"].as_str().unwrap().into(),
            sha256: f["sha256"].as_str().unwrap().into(),
            size: 1,
            preview: None,
        });
        let at = at.map(|p| grant_place::Place::new("acme/app", p).unwrap());
        let r = accept(
            &self.pool,
            Some(&st),
            &self.me(),
            &args,
            (Some(&t.cause), None, Some(&self.op)),
            &Header::Digests(files.collect()),
            at.as_ref(),
        )
        .await
        .expect("answered");
        let v: Value = serde_json::from_str(&r).unwrap();
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    /// `more` 는 본문에 더하는 칸, `at` 은 위치.
    async fn raw(
        &self,
        t: &Turn,
        command: &str,
        more: Value,
        at: Option<&str>,
    ) -> axum::response::Response {
        let mut b = json!({ "leaseId": t.lease, "token": t.token, "command": command, "cwd": "/w", "os": "mac" });
        for (k, v) in more.as_object().unwrap() {
            b[k] = v.clone();
        }
        let mut r = Request::builder()
            .method("POST")
            .header("content-type", "application/json");
        if let Some(p) = at {
            r = r.header(grant_place::PLACE_HEADER, place(p));
        }
        let (me, auth) = self.who();
        let st = Arc::new(JudgeState {
            read: self.pool.clone(),
            write: Some(self.write.clone()),
        });
        let req = r.body(Body::from(b.to_string())).unwrap();
        judge_route(State(st), RequireAccount(me, auth), req).await
    }

    async fn ask(&self, t: &Turn, command: &str, more: Value, at: Option<&str>) -> Value {
        let r = self.raw(t, command, more, at).await;
        assert_eq!(r.status(), 200);
        serde_json::from_slice(&to_bytes(r.into_body(), 1 << 20).await.unwrap()).unwrap()
    }

    async fn plain(&self, t: &Turn, command: &str) -> Value {
        self.ask(t, command, json!({}), None).await
    }
}

fn open(term: &str, id: &str) -> Value {
    json!({ "state": "open", "term": term, "grantId": id, "filesChanged": null })
}

fn why(v: &Value) -> &str {
    assert_eq!(v["state"], "closed", "{v}");
    v["reason"].as_str().unwrap()
}

#[tokio::test]
async fn off_and_shadow_answer_off_and_use_nothing() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(true).await;
    let g = e.given("make a && make b", "once", &t, &json!([])).await;
    for v in ["off", "shadow"] {
        e.switch(v).await;
        assert_eq!(
            e.plain(&t, "make a && make b").await,
            json!({ "state": "off" })
        );
    }
    assert_eq!(e.uses(&g).await, 0);
}

#[tokio::test]
async fn on_without_confirmed_privileges_is_503() {
    let Some(e) = env(false).await else { return };
    let t = e.turn(true).await;
    let g = e.given("make a && make b", "once", &t, &json!([])).await;
    let r = e.raw(&t, "make a && make b", json!({}), None).await;
    assert_eq!(r.status(), 503);
    assert_eq!(e.uses(&g).await, 0);
}

#[tokio::test]
async fn one_time_approval_opens_the_same_line_once() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(false).await;
    let line = "make a && make b";
    assert_eq!(
        e.plain(&t, line).await,
        json!({ "state": "closed", "reason": "no_approval", "cards": ["once", "turn"] })
    );
    let g = e.given(line, "once", &t, &json!([])).await;
    assert_eq!(why(&e.plain(&t, "make a && make c").await), "no_approval");
    assert_eq!(e.plain(&t, "  make a && make b ").await, open("once", &g));
    assert_eq!(e.uses(&g).await, 1);
    assert_eq!(why(&e.plain(&t, line).await), "no_approval");
    let audits: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where action = 'permission.command_used' and detail->>'grantId' = $1",
    )
    .bind(&g)
    .fetch_one(&e.pool)
    .await
    .unwrap();
    assert_eq!(audits, 1);

    // 한꺼번에 와도 한 번만 열린다.
    for _ in 0..5 {
        let g = e.given(line, "once", &t, &json!([])).await;
        let ask = || e.plain(&t, line);
        let (a, b, c, d) = tokio::join!(ask(), ask(), ask(), ask());
        let n = [a, b, c, d].iter().filter(|v| v["state"] == "open").count();
        assert_eq!((n, e.uses(&g).await), (1, 1));
    }
}

#[tokio::test]
async fn wrapper_only_lines_stay_closed_and_keep_the_approval() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(true).await;
    for line in [
        "make a && git push origin x",
        "cd r; gh pr merge 1",
        "git push origin x",
    ] {
        let g = e.given(line, "once", &t, &json!([])).await;
        let v = e.plain(&t, line).await;
        assert_eq!(
            v,
            json!({ "state": "closed", "reason": "wrapper_only", "cards": [] })
        );
        assert_eq!(e.uses(&g).await, 0, "{line}");
    }
}

#[tokio::test]
async fn longer_approvals_are_used_first() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(true).await;
    let line = "make test";
    let once = e.given(line, "once", &t, &json!([])).await;
    let turn = e.given(line, "turn", &t, &json!([])).await;
    e.asked_at(&turn, "api").await;
    let week = e.week("Bash(make test)", "web").await;
    let at = |p| e.ask(&t, line, json!({}), Some(p));
    assert_eq!(at("web").await, open("seven_days", &week));
    assert_eq!((e.uses(&once).await, e.uses(&turn).await), (0, 0));
    // 다른 폴더에서는 그 7일이 통하지 않는다.
    assert_eq!(at("api").await, open("turn", &turn));
    assert_eq!(e.uses(&once).await, 0);
}

#[tokio::test]
async fn seven_days_needs_a_turn_from_a_person() {
    let Some(e) = env(true).await else { return };
    let (person, nobody) = (e.turn(true).await, e.turn(false).await);
    let bound = e.week("Bash(make test)", "web").await;
    let wide = e.week("Bash(git log:*)", "").await;
    for (line, id) in [
        ("make test", &bound),
        // 뒤가 보기뿐이면 첫 조각의 허가로 연다.
        ("make test | tail -5", &bound),
        ("git log --oneline", &wide),
        ("git log | tail -5", &wide),
    ] {
        let ask = |t| e.ask(t, line, json!({}), Some("web"));
        assert_eq!(ask(&person).await, open("seven_days", id), "{line}");
        assert_eq!(why(&ask(&nobody).await), "no_approval", "{line}");
    }
    for line in ["make test | tee a", "git log & x", "git logx"] {
        let v = e.ask(&person, line, json!({}), Some("web")).await;
        assert_eq!(v["state"], "closed", "{line}: {v}");
    }
    e.clear().await;
    assert_eq!(why(&e.plain(&person, "make test").await), "no_approval");
}

#[tokio::test]
async fn measured_files_bind_and_noted_files_only_inform() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(false).await;
    let file = |c| json!([{ "path": "/k/config", "sha256": sha(c) }]);
    let g = e.given(KUBE, "once", &t, &file('a')).await;
    assert_eq!(why(&e.plain(&t, KUBE).await), "file_list");
    let with = |c| e.ask(&t, KUBE, json!({ "files": file(c) }), None);
    assert_eq!(why(&with('b').await), "no_approval");
    assert_eq!(e.uses(&g).await, 0);
    assert_eq!(with('a').await, open("once", &g));

    for (now, want) in [
        (json!('a'), json!(false)),
        (json!('b'), json!(true)),
        (Value::Null, Value::Null),
    ] {
        let g = e.given("make a && make b", "once", &t, &json!([])).await;
        let more = match now.as_str() {
            Some(c) => json!({ "notedFiles": [{ "path": "/w/Makefile", "sha256": c.repeat(64) }] }),
            None => json!({}),
        };
        let v = e.ask(&t, "make a && make b", more, None).await;
        assert_eq!((&v["grantId"], &v["filesChanged"]), (&json!(g), &want));
    }
}

#[tokio::test]
async fn a_dead_or_foreign_lease_is_closed() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(true).await;
    let g = e.given("make a && make b", "once", &t, &json!([])).await;
    let bad = Turn {
        token: "x".into(),
        lease: t.lease.clone(),
        cause: t.cause.clone(),
    };
    assert_eq!(
        why(&e.plain(&bad, "make a && make b").await),
        "lease_invalid"
    );
    sqlx::query("update secret_turn_lease set ended_at = now() where id = $1::uuid")
        .bind(&t.lease)
        .execute(&e.pool)
        .await
        .unwrap();
    assert_eq!(why(&e.plain(&t, "make a && make b").await), "lease_invalid");
    assert_eq!(e.uses(&g).await, 0);
}

/// 임대의 위임장에 적힌 도구 줄 — 적힌 칸으로 종류를 가르고, 지키지 못하는 칸이 있으면 쓰지 않는다.
#[tokio::test]
async fn mandate_lines_are_split_by_their_limits() {
    let Some(e) = bare().await else { return };
    e.confirm().await;
    let t = e.turn(true).await;
    let mandate = e.mandate(&t).await;
    let (later, past) = ("2999-01-01T00:00:00.000Z", "2020-01-01T00:00:00.000Z");
    for (limits, want) in [
        (json!({ "until": later }), Some("mandate")),
        (json!({ "until": past }), None),
        (
            json!({ "turnCause": t.cause, "until": later }),
            Some("turn"),
        ),
        (json!({ "turnCause": t.cause, "until": past }), None),
        (json!({ "turnCause": e.root, "until": later }), None),
        (json!({ "until": later, "uses": 1 }), None),
        (json!({ "until": later, "other": 1 }), None),
    ] {
        let id = one(
            &e.pool,
            "insert into mandate_line(mandate_id, cap, scope, limits, granted_by, via) \
             values ($1::uuid, 'tool', 'Bash(git log:*)', $2::jsonb, $3::uuid, 'button') returning id::text",
            &[&mandate, &limits.to_string(), &e.owner],
        )
        .await;
        let v = e.plain(&t, "git log --oneline").await;
        match want {
            Some(term) => assert_eq!(v, open(term, &id), "{limits}"),
            None => assert_eq!(why(&v), "no_approval", "{limits}"),
        }
        one(
            &e.pool,
            "delete from mandate_line where id = $1::uuid returning id::text",
            &[&id],
        )
        .await;
    }
}

/// 켜기 전에 준 규칙 · 청한 줄 · 여는가.
const GIVEN_BEFORE: &[(&str, &str, bool)] = &[
    (
        "Bash(kubectl apply -f /w/x.yaml)",
        "kubectl apply -f /w/x.yaml",
        false,
    ),
    (
        "Bash(kubectl --kubeconfig /k/config --context c1 get pods)",
        KUBE,
        false,
    ),
    ("Bash(kubectl apply:*)", "kubectl apply -f /w/x.yaml", false),
    (
        "Bash(kubectl get pods:*)",
        "kubectl get pods --context other",
        false,
    ),
    (
        "Bash(kubectl get pods:*)",
        "kubectl get pods | tail -5",
        false,
    ),
    ("Bash(helm list:*)", "helm list -A", false),
    ("Bash(kubectl get pods)", "kubectl get pods", true),
    ("Bash(kubectl get pods)", "kubectl get pods | tail -5", true),
    (
        "Bash(kubectl -n web exec p --:*)",
        "kubectl -n web exec p -- ls",
        true,
    ),
    ("Bash(git log:*)", "git log --oneline", true),
];

fn kube_files() -> Value {
    json!({ "files": [{ "path": "/k/config", "sha256": sha('a') }] })
}

/// 켜기 전에 준 7일 허가도 지금 카드와 같은 기준으로 다시 본다.
#[tokio::test]
async fn seven_day_rules_given_before_are_checked_again() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(true).await;
    for (rule, line, opens) in GIVEN_BEFORE {
        let id = e.week(rule, "").await;
        let v = e.ask(&t, line, kube_files(), None).await;
        if *opens {
            assert_eq!(v, open("seven_days", &id), "{rule}");
        } else {
            assert_eq!(why(&v), "no_approval", "{rule}");
        }
        e.clear().await;
    }
}

/// 위임장의 상시 줄도 같다.
#[tokio::test]
async fn mandate_rules_given_before_are_checked_again() {
    let Some(e) = bare().await else { return };
    e.confirm().await;
    let t = e.turn(true).await;
    let mandate = e.mandate(&t).await;
    let limits = json!({ "until": "2999-01-01T00:00:00.000Z" }).to_string();
    for (rule, line, opens) in GIVEN_BEFORE {
        let id = one(
            &e.pool,
            "insert into mandate_line(mandate_id, cap, scope, limits, granted_by, via) \
             values ($1::uuid, 'tool', $2, $3::jsonb, $4::uuid, 'button') returning id::text",
            &[&mandate, rule, &limits, &e.owner],
        )
        .await;
        let v = e.ask(&t, line, kube_files(), None).await;
        if *opens {
            assert_eq!(v, open("mandate", &id), "{rule}");
        } else {
            assert_eq!(why(&v), "no_approval", "{rule}");
        }
        one(
            &e.pool,
            "delete from mandate_line where id = $1::uuid returning id::text",
            &[&id],
        )
        .await;
    }
}

/// 1회와 이번 실행은 청한 위치에서만 열리고, 다른 위치에서는 쓰이지도 않는다.
#[tokio::test]
async fn short_approvals_open_only_where_they_were_asked() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(true).await;
    let line = "bash x.sh";
    let ask = |p| e.ask(&t, line, json!({}), p);
    for term in ["once", "turn"] {
        let g = e.given(line, term, &t, &json!([])).await;
        e.asked_at(&g, "web").await;
        for other in [Some("api"), Some("."), None] {
            assert_eq!(why(&ask(other).await), "no_approval", "{term} {other:?}");
        }
        assert_eq!(e.uses(&g).await, 0, "{term}");
        assert_eq!(ask(Some("web")).await, open(term, &g));
        e.clear().await;
        // 위치를 적지 못한 승인은 지금 위치도 모를 때만 열린다.
        let g = e.given(line, term, &t, &json!([])).await;
        assert_eq!(why(&ask(Some("api")).await), "no_approval", "{term}");
        assert_eq!(e.uses(&g).await, 0, "{term}");
        assert_eq!(ask(None).await, open(term, &g));
        e.clear().await;
    }
    // 여기서 청한 것이 있으면 다른 위치의 것을 건너뛰고 그것을 쓴다.
    let far = e.given(line, "once", &t, &json!([])).await;
    e.asked_at(&far, "web").await;
    let near = e.given(line, "once", &t, &json!([])).await;
    e.asked_at(&near, "api").await;
    assert_eq!(ask(Some("api")).await, open("once", &near));
    assert_eq!(e.uses(&far).await, 0);
}

/// 옛 입구도 켜져 있을 때만 위치를 본다.
#[tokio::test]
async fn the_old_entry_checks_the_folder_only_when_on() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(true).await;
    let files = json!([{ "path": "/k/config", "sha256": sha('a') }]);
    for v in ["on", "shadow", "off"] {
        e.switch(v).await;
        let g = e.given(KUBE, "once", &t, &files).await;
        e.asked_at(&g, "web").await;
        let open = e.old_match(&t, KUBE, &files, Some("api")).await;
        assert_eq!(open, v != "on", "{v}");
        assert_eq!(e.uses(&g).await, i32::from(open), "{v}");
        if v == "on" {
            assert!(e.old_match(&t, KUBE, &files, Some("web")).await);
        }
        e.clear().await;
    }
}

/// 명령 카드는 7일을 둘 수 없는 줄이어도 청한 위치를 적고, 기다리는 카드도 위치별로 가른다.
#[tokio::test]
async fn a_command_card_remembers_where_it_was_asked() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(true).await;
    let none = json!([]);
    let line = "bash x.sh";
    let web = e.request(&t, line, &none, Some("web")).await;
    let id = web["requestId"].as_str().expect("card").to_owned();
    let at = one(
        &e.pool,
        "select repo || ':' || repo_path from permission_request where id = $1::uuid",
        &[&id],
    )
    .await;
    assert_eq!(at, "acme/app:web");
    let again = e.request(&t, line, &none, Some("web")).await;
    assert_eq!(
        (&again["requestId"], &again["pending"]),
        (&json!(id), &json!(true))
    );
    let api = e.request(&t, line, &none, Some("api")).await;
    assert!(
        api["requestId"].is_string() && api["requestId"] != json!(id),
        "{api}"
    );
}

/// 「이미 허가됨」은 실행 직전의 판정이 열 것만 가리킨다.
#[tokio::test]
async fn already_granted_follows_the_verdict() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(true).await;
    let files = json!([{ "path": "/k/config", "sha256": sha('a') }]);
    // 1회·이번 실행까지만 둘 수 있는 줄이다.
    let line = "kubectl --kubeconfig /k/config --context c1 exec web -- git push origin x";
    let already = async |v: &str, at: &str| {
        e.switch(v).await;
        let r = e.request(&t, line, &files, Some(at)).await;
        sqlx::query(
            "delete from permission_request where agent_id = $1::uuid and status = 'pending'",
        )
        .bind(&e.agent)
        .execute(&e.pool)
        .await
        .unwrap();
        assert!(
            r["alreadyGranted"] == true || r["requestId"].is_string(),
            "{r}"
        );
        r["alreadyGranted"] == true
    };
    let hour = e.given(line, "hour", &t, &files).await;
    e.asked_at(&hour, "web").await;
    for v in ["on", "shadow", "off"] {
        assert_eq!(already(v, "web").await, v != "on", "{v}");
    }
    let g = e.given(line, "once", &t, &files).await;
    e.asked_at(&g, "web").await;
    assert!(already("on", "web").await);
    assert!(!already("on", "api").await);
    assert!(already("off", "api").await);
    assert_eq!(e.uses(&g).await, 0);
}

/// 위임장의 이번 턴 줄도 청한 위치에서만 열린다.
#[tokio::test]
async fn a_turn_line_opens_only_where_it_was_asked() {
    let Some(e) = bare().await else { return };
    e.confirm().await;
    let t = e.turn(true).await;
    let mandate = e.mandate(&t).await;
    for (path, opens) in [("web", Some("web")), ("", None)] {
        let req = one(
            &e.pool,
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at, status, repo, repo_path) \
             values ($1::uuid, 'tool', 'Bash(make test)', 'r', $2::uuid, $3::uuid, now() + interval '1 hour', 'granted', \
                     case when $4 <> '' then 'acme/app' end, nullif($4, '')) returning id::text",
            &[&e.agent, &e.ch, &e.root, path],
        )
        .await;
        let limits = json!({ "turnCause": t.cause, "until": "2999-01-01T00:00:00.000Z" });
        let id = one(
            &e.pool,
            "insert into mandate_line(mandate_id, cap, scope, limits, granted_by, via, request_id) \
             values ($1::uuid, 'tool', 'Bash(make test)', $2::jsonb, $3::uuid, 'button', $4::uuid) returning id::text",
            &[&mandate, &limits.to_string(), &e.owner, &req],
        )
        .await;
        let ask = |p| e.ask(&t, "make test", json!({}), p);
        for p in [Some("web"), Some("api"), None] {
            let v = ask(p).await;
            if p == opens {
                assert_eq!(v, open("turn", &id), "{path} {p:?}");
            } else {
                assert_eq!(why(&v), "no_approval", "{path} {p:?}");
            }
        }
        sqlx::query("delete from mandate_line where id = $1::uuid")
            .bind(&id)
            .execute(&e.pool)
            .await
            .unwrap();
    }
}

/// 어느 폴더에서나 같은 일을 하는 규칙의 이번 턴 줄은 위치를 적지 않으므로 위치를 알아도 열린다.
#[tokio::test]
async fn a_turn_line_that_needs_no_folder_opens_anywhere() {
    let Some(e) = bare().await else { return };
    e.confirm().await;
    let t = e.turn(true).await;
    let mandate = e.mandate(&t).await;
    let limits = json!({ "turnCause": t.cause, "until": "2999-01-01T00:00:00.000Z" });
    let id = one(
        &e.pool,
        "insert into mandate_line(mandate_id, cap, scope, limits, granted_by, via) \
         values ($1::uuid, 'tool', 'Bash(git log:*)', $2::jsonb, $3::uuid, 'button') returning id::text",
        &[&mandate, &limits.to_string(), &e.owner],
    )
    .await;
    for p in [Some("web"), None] {
        let v = e.ask(&t, "git log --oneline", json!({}), p).await;
        assert_eq!(v, open("turn", &id), "{p:?}");
    }
}

/// 위치 칸을 확인하기 전에는 승인을 쓰지 않고, 기다리는 카드도 가리키지 않고, 새 카드도 세우지 않는다.
#[tokio::test]
async fn nothing_is_used_or_asked_before_the_place_columns_are_confirmed() {
    let Some(e) = env(false).await else { return };
    let t = e.turn(true).await;
    let files = json!([{ "path": "/k/config", "sha256": sha('a') }]);
    let count = "select count(*)::text from permission_request where agent_id = $1::uuid and status = 'pending'";
    let g = e.given(KUBE, "once", &t, &files).await;
    e.asked_at(&g, "web").await;
    for p in [Some("web"), Some("api"), None] {
        assert!(!e.old_match(&t, KUBE, &files, p).await, "{p:?}");
        let r = e.request(&t, KUBE, &files, p).await;
        assert_eq!(r["error"]["code"], "not_ready", "{r}");
    }
    assert_eq!(e.uses(&g).await, 0);
    assert_eq!(one(&e.pool, count, &[&e.agent]).await, "0");
    // 꺼져 있으면 확인과 상관없이 전과 같다.
    e.switch("off").await;
    assert!(e.old_match(&t, KUBE, &files, Some("api")).await);
    e.switch("on").await;
    e.confirm().await;
    let r = e.request(&t, KUBE, &files, Some("web")).await;
    assert!(r["requestId"].is_string(), "{r}");
}

/// 파일이 달라져 다시 청해도 다른 위치에서 기다리는 카드는 닫지 않는다.
#[tokio::test]
async fn a_changed_file_replaces_only_the_card_of_the_same_folder() {
    let Some(e) = env(true).await else { return };
    let t = e.turn(true).await;
    let file = |c| json!([{ "path": "/k/config", "sha256": sha(c) }]);
    let id = |v: &Value| v["requestId"].as_str().expect("card").to_owned();
    let status = "select status::text from permission_request where id = $1::uuid";
    let web = id(&e.request(&t, KUBE, &file('a'), Some("web")).await);
    let api = id(&e.request(&t, KUBE, &file('b'), Some("api")).await);
    assert_eq!(one(&e.pool, status, &[&web]).await, "pending");
    let next = id(&e.request(&t, KUBE, &file('c'), Some("web")).await);
    assert_ne!(next, web);
    assert_eq!(one(&e.pool, status, &[&web]).await, "superseded");
    assert_eq!(one(&e.pool, status, &[&api]).await, "pending");
}
