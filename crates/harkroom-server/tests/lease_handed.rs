//! 기기를 넘겨받은 턴이 앞 기기의 「이번 한 번」 승인을 한 번 이어 쓰는지(`core/lease_handed.rs`) 실제 Postgres 로 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다). 승인을 쓰고 카드를 옮겨 묶는 문장은
//! `HARKROOM_TEST_WRITE_DATABASE_URL`(그 칸만 가진 쓰기 역할)로 돈다.
use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use harkroom_server::auth::{Account, Auth, Operator, RequireAccount, Via};
use harkroom_server::core::command_match::{MatchState, match_route};
use harkroom_server::core::command_request_state::{StateState, state_route};
use harkroom_server::core::decide_approve::INSERT_COMMAND_GRANT;
use harkroom_server::core::lease_handed::{Handed, adopt, handed_from};
use harkroom_server::core::mcp::permission_request::accept;
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::permission_command::{Digest, Header};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

const CMD: &str = "kubectl --kubeconfig /k/config --context c1 get pods";
const FILE: &str = "/k/config";

struct Fx {
    pool: PgPool,
    write: PgPool,
    owner: Account,
    other: Account,
    agent: Account,
    ch: String,
    cause: String,
    op1: String,
    op2: String,
    op3: String,
}

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id: String = sqlx::query_scalar(
        "insert into account(handle, display_name, kind, login_id, role) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end, 'member') returning id::text",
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

async fn msg(pool: &PgPool, ch: &str, by: &str) -> String {
    sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'x', 'user') returning id::text",
    )
    .bind(ch)
    .bind(by)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn fx() -> Option<Fx> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(u) => PgPool::connect(&u).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let owner = mk(&pool, "lh-owner", "human").await;
    let other = mk(&pool, "lh-other", "human").await;
    let agent = mk(&pool, "lh-agent", "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&agent.id)
    .bind(&owner.id)
    .execute(&pool)
    .await
    .unwrap();
    let ch: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('lh', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&owner.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let cause = msg(&pool, &ch, &owner.id).await;
    let mut ops = Vec::new();
    for n in ["lh-1", "lh-2", "lh-3"] {
        let id: String = sqlx::query_scalar(
            "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $2) returning id::text",
        )
        .bind(&owner.id)
        .bind(n)
        .fetch_one(&pool)
        .await
        .unwrap();
        ops.push(id);
    }
    assert!(
        harkroom_server::core::grant_place::prepare(&pool, &pool)
            .await
            .unwrap()
            .is_empty()
    );
    let [op1, op2, op3] = ops.try_into().unwrap();
    Some(Fx {
        pool,
        write,
        owner,
        other,
        agent,
        ch,
        cause,
        op1,
        op2,
        op3,
    })
}

impl Fx {
    async fn judge(&self, value: &str) {
        sqlx::query(
            "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
        )
        .bind(value)
        .execute(&self.pool)
        .await
        .unwrap();
        harkroom_server::core::switches::reload(&self.pool)
            .await
            .unwrap();
    }

    /// 이 명령의 허락된 승인 하나(요청 id, 승인 id). `lease` 가 없으면 어느 임대에도 묶이지 않는다.
    async fn given(
        &self,
        command: &str,
        files: &Value,
        once: bool,
        lease: Option<&str>,
    ) -> (String, String) {
        let req: String = sqlx::query_scalar(
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at, status, \
                file_digests, origin_lease_id) \
             values ($1::uuid, 'command', $2, 'r', $3::uuid, $4::uuid, now() + interval '1 hour', 'granted', $5::jsonb, $6::uuid) \
             returning id::text",
        )
        .bind(&self.agent.id)
        .bind(command)
        .bind(&self.ch)
        .bind(&self.cause)
        .bind(files.to_string())
        .bind(lease)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let grant = sqlx::query_scalar(
            "insert into command_grant(agent_id, channel_id, thread_root_id, command, single_use, expires_at, granted_by, request_id, \
                file_digests, lease_id) \
             values ($1::uuid, $2::uuid, $3::uuid, $4, $5, now() + interval '1 hour', $6::uuid, $7::uuid, $8::jsonb, $9::uuid) \
             returning id::text",
        )
        .bind(&self.agent.id)
        .bind(&self.ch)
        .bind(&self.cause)
        .bind(command)
        .bind(once)
        .bind(&self.owner.id)
        .bind(&req)
        .bind(files.to_string())
        .bind(lease)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        (req, grant)
    }

    /// 쓴 횟수와, 쓴 때가 적혔는가.
    async fn used(&self, grant: &str) -> (i32, bool) {
        sqlx::query_as(
            "select use_count::int4, used_at is not null from command_grant where id = $1::uuid",
        )
        .bind(grant)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 명령 하나를 쓸 수 있는지 묻는다 — 답 전체.
    async fn ask_match(&self, lease: &str, name: &str, command: &str, files: &Value) -> Value {
        let st = Arc::new(MatchState {
            read: self.pool.clone(),
            write: self.write.clone(),
        });
        let b = json!({ "leaseId": lease, "token": format!("tok-{name}"), "command": command, "cwd": "/w", "files": files });
        body(match_route(State(st), self.who(&self.op1), req(b)).await).await
    }
}

/// 1회·이번 실행까지만 둘 수 있는 줄.
const SHORT: &str = "kubectl --kubeconfig /k/config --context c1 exec web -- git push origin x";
/// 승인으로 열지 않는 줄.
const CLOSED: &str = "git push origin x";

/// 판정이 닫은 명령은 승인을 쓰지 않고, 연 승인 하나만 쓴다.
#[tokio::test]
async fn a_closed_command_keeps_its_approval() {
    let Some(f) = fx().await else { return };
    let none = json!([]);
    let files = json!([{ "path": FILE, "sha256": sha('a') }]);
    let lease = f.lease("a", &f.op1, None).await;
    let allow = async |c: &str, files: &Value| f.ask_match(&lease, "a", c, files).await;
    for value in ["on", "shadow", "off"] {
        f.judge(value).await;
        let on = value == "on";
        // 래퍼로만 하는 줄: 켜면 닫고 쓰지 않는다(`match` 는 이 꼴을 승인을 찾기 전에 거절한다).
        let (r, g) = f.given(CLOSED, &none, true, Some(&lease)).await;
        let now = json!({ "command": CLOSED, "files": [] });
        let word = f.state_with(&lease, "a", &f.op1, &r, now).await;
        assert_eq!(word, if on { "unknown" } else { "granted" }, "{value}");
        assert_eq!(
            f.used(&g).await,
            if on { (0, false) } else { (1, true) },
            "{value}"
        );
        // 한 시간을 둘 수 없는 줄: 켜면 그 승인은 안 쓰고, 1회 승인이 있으면 그것을 쓴다.
        let (_, hour) = f.given(SHORT, &files, false, None).await;
        let v = allow(SHORT, &files).await;
        assert_eq!(v["allow"], json!(!on), "{value}: {v}");
        let (_, once) = f.given(SHORT, &files, true, None).await;
        let v = allow(SHORT, &files).await;
        assert_eq!(
            v["grantId"],
            json!(if on { &once } else { &hour }),
            "{value}"
        );
        assert_eq!(f.used(&hour).await.0, if on { 0 } else { 2 }, "{value}");
        assert_eq!(f.used(&once).await.0, i32::from(on), "{value}");
        assert_eq!(allow(SHORT, &files).await["allow"], json!(!on), "{value}");
        sqlx::query("delete from command_grant where agent_id = $1::uuid")
            .bind(&f.agent.id)
            .execute(&f.pool)
            .await
            .unwrap();
    }
}

/// 같은 물음이 한꺼번에 와도 승인 하나는 한 번만 쓰인다.
#[tokio::test]
async fn one_approval_is_used_once_under_concurrency() {
    let Some(f) = fx().await else { return };
    let files = json!([{ "path": FILE, "sha256": sha('a') }]);
    let lease = f.lease("a", &f.op1, None).await;
    for value in ["on", "off"] {
        f.judge(value).await;
        for round in 0..10 {
            let (r, g) = f.given(CMD, &files, true, Some(&lease)).await;
            let ask = || f.ask_match(&lease, "a", CMD, &files);
            let (a, b, c, d) = tokio::join!(ask(), ask(), ask(), f.state(&lease, "a", &f.op1, &r));
            let n = [a, b, c].iter().filter(|v| v["allow"] == true).count()
                + usize::from(d == "granted");
            assert_eq!(n, 1, "{value} {round}");
            assert_eq!(f.used(&g).await, (1, true), "{value} {round}");
        }
    }
}

impl Fx {
    /// 임대 하나(토큰은 `tok-<이름>`). 앞 임대를 주면 그것을 끝내고 `reissue_of` 로 잇는다.
    async fn lease(&self, name: &str, op: &str, from: Option<&str>) -> String {
        if let Some(p) = from {
            self.set(p, "ended_at = now()").await;
        }
        sqlx::query_scalar(
            "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                expires_at, principal_account_id, reissue_of) \
             values (encode(sha256(convert_to($1, 'UTF8')), 'hex'), $2::uuid, $3::uuid, $4::uuid, $5::uuid, $4::uuid, \
                now() + interval '15 minutes', $6::uuid, $7::uuid) returning id::text",
        )
        .bind(format!("tok-{name}"))
        .bind(&self.agent.id)
        .bind(op)
        .bind(&self.cause)
        .bind(&self.ch)
        .bind(&self.owner.id)
        .bind(from)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn set(&self, lease: &str, what: &str) {
        let q = format!("update secret_turn_lease set {what} where id = $1::uuid");
        sqlx::query(sqlx::AssertSqlSafe(q))
            .bind(lease)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// 그 임대에 묶인 기다리는 카드.
    async fn request(&self, lease: &str, sha: &str) -> String {
        sqlx::query_scalar(
            "insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at, \
                file_digests, origin_lease_id) \
             values ($1::uuid, 'command', $2, 'r', $3::uuid, $4::uuid, now() + interval '1 hour', $5::jsonb, $6::uuid) \
             returning id::text",
        )
        .bind(&self.agent.id)
        .bind(CMD)
        .bind(&self.ch)
        .bind(&self.cause)
        .bind(json!([{ "path": FILE, "sha256": sha }]).to_string())
        .bind(lease)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 소유자가 카드를 승인한다(운영과 같은 INSERT).
    async fn approve(&self, req: &str, once: bool) -> String {
        sqlx::query("update permission_request set status = 'granted' where id = $1::uuid")
            .bind(req)
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query_scalar(INSERT_COMMAND_GRANT)
            .bind(&self.agent.id)
            .bind(&self.ch)
            .bind(&self.cause)
            .bind(CMD)
            .bind(once)
            .bind("2999-01-01T00:00:00.000Z")
            .bind(&self.owner.id)
            .bind(req)
            .bind("2026-01-01T00:00:00.000Z")
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    fn who(&self, op: &str) -> RequireAccount {
        RequireAccount(
            self.agent.clone(),
            Auth {
                account: Some(self.agent.clone()),
                operator: Some(Operator {
                    id: op.into(),
                    owner_account_id: self.owner.id.clone(),
                    name: "n".into(),
                }),
                credential_hash: None,
                via: Some(Via::Operator),
            },
        )
    }

    /// 그 기기가 명령을 쓸 수 있는지 묻는다(`POST /agent/command-grants/match`).
    async fn check(&self, lease: &str, name: &str, op: &str, sha: &str) -> bool {
        let st = Arc::new(MatchState {
            read: self.pool.clone(),
            write: self.write.clone(),
        });
        let b = json!({ "leaseId": lease, "token": format!("tok-{name}"), "command": CMD, "cwd": "/w",
            "files": [{ "path": FILE, "sha256": sha }] });
        let v = body(match_route(State(st), self.who(op), req(b)).await).await;
        v["allow"].as_bool().unwrap_or_else(|| panic!("{v}"))
    }

    /// 카드의 답을 묻는다(`POST /agent/command-requests/state`) — 지금 잰 지문은 `sha('a')`.
    async fn state(&self, lease: &str, name: &str, op: &str, request: &str) -> String {
        let now = json!({ "command": CMD, "files": [{ "path": FILE, "sha256": sha('a') }] });
        self.state_with(lease, name, op, request, now).await
    }

    async fn state_with(
        &self,
        lease: &str,
        name: &str,
        op: &str,
        request: &str,
        measured: Value,
    ) -> String {
        let st = Arc::new(StateState {
            read: self.pool.clone(),
            write: self.write.clone(),
        });
        let mut b =
            json!({ "leaseId": lease, "token": format!("tok-{name}"), "requestId": request });
        b.as_object_mut()
            .unwrap()
            .extend(measured.as_object().unwrap().clone());
        let v = body(state_route(State(st), self.who(op), req(b)).await).await;
        v["state"].as_str().unwrap().to_owned()
    }

    /// hook 이 카드를 청한다(`permission.request` kind=command, bindTurn).
    async fn ask(&self, op: &str, sha: &str) -> Value {
        let st = PostState {
            read: self.pool.clone(),
            write: self.pool.clone(),
            implicit_ok: true,
        };
        let args = json!({ "kind": "command", "command": CMD, "reason": "r", "channelId": self.ch,
            "threadRootId": self.cause, "bindTurn": true });
        let files = Header::Digests(vec![Digest {
            path: FILE.into(),
            sha256: sha.into(),
            size: 1,
            preview: None,
        }]);
        let r = accept(
            &self.pool,
            Some(&st),
            &self.agent,
            &args,
            (Some(&self.cause), None, Some(op)),
            &files,
            None,
        )
        .await
        .expect("answered");
        let v: Value = serde_json::from_str(&r).unwrap();
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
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
async fn new_device_uses_the_approval_once() {
    let Some(f) = fx().await else { return };
    let a = f.lease("a", &f.op1, None).await;
    let r = f.request(&a, &sha('a')).await;
    f.approve(&r, true).await;
    let b = f.lease("b", &f.op2, Some(&a)).await;
    // 끝난 앞 임대는 더 못 쓰고, 지문이 다르면 새 기기도 못 쓴다.
    assert!(!f.check(&a, "a", &f.op1, &sha('a')).await);
    assert!(!f.check(&b, "b", &f.op2, &sha('b')).await, "다른 지문");
    // hook 은 이미 허락됐다는 답을 받고 물어서 한 번 쓴다.
    let v = f.ask(&f.op2, &sha('a')).await;
    assert_eq!(v["alreadyGranted"], json!(true), "{v}");
    assert!(f.check(&b, "b", &f.op2, &sha('a')).await);
    assert!(!f.check(&b, "b", &f.op2, &sha('a')).await, "두 번째");
    let v = f.ask(&f.op2, &sha('a')).await;
    assert_eq!(v["alreadyGranted"], Value::Null, "쓴 승인: {v}");
    assert!(v["requestId"].is_string());
}

#[tokio::test]
async fn used_expired_or_undecidable_approval_is_refused() {
    let Some(f) = fx().await else { return };
    let a = f.lease("a", &f.op1, None).await;
    let g = f.approve(&f.request(&a, &sha('a')).await, true).await;
    assert!(f.check(&a, "a", &f.op1, &sha('a')).await, "앞 기기가 쓴다");
    let b = f.lease("b", &f.op2, Some(&a)).await;
    assert!(!f.check(&b, "b", &f.op2, &sha('a')).await, "앞 기기가 썼다");
    let grant = |what: &'static str| {
        let (pool, g) = (f.pool.clone(), g.clone());
        async move {
            let q = format!("update command_grant set {what} where id = $1::uuid");
            sqlx::query(sqlx::AssertSqlSafe(q))
                .bind(g)
                .execute(&pool)
                .await
                .unwrap();
        }
    };
    grant("used_at = null, expires_at = now() - interval '1 second'").await;
    assert!(!f.check(&b, "b", &f.op2, &sha('a')).await, "만료");
    grant("expires_at = now() + interval '1 hour', single_use = false").await;
    assert!(
        !f.check(&b, "b", &f.op2, &sha('a')).await,
        "1회 승인만 잇는다"
    );
    grant("single_use = true").await;
    sqlx::query("update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid")
        .bind(&f.agent.id)
        .bind(&f.other.id)
        .execute(&f.pool)
        .await
        .unwrap();
    assert!(
        !f.check(&b, "b", &f.op2, &sha('a')).await,
        "승인한 사람이 이제 못 정한다"
    );
    let v = f.ask(&f.op2, &sha('a')).await;
    assert_eq!(v["alreadyGranted"], Value::Null, "못 쓰는 승인: {v}");
    sqlx::query("update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid")
        .bind(&f.agent.id)
        .bind(&f.owner.id)
        .execute(&f.pool)
        .await
        .unwrap();
    assert!(f.check(&b, "b", &f.op2, &sha('a')).await, "대조군");
}

#[tokio::test]
async fn only_one_of_many_askers_wins() {
    let Some(f) = fx().await else { return };
    let a = f.lease("a", &f.op1, None).await;
    for round in 0..5 {
        let r = f.request(&a, &sha('a')).await;
        f.approve(&r, true).await;
        let name = format!("b{round}");
        let b = f.lease(&name, &f.op2, Some(&a)).await;
        let digest = sha('a');
        let one = || f.check(&b, &name, &f.op2, &digest);
        let state = f.state(&b, &name, &f.op2, &r);
        let (w, x, y, z, s) = tokio::join!(one(), one(), one(), one(), state);
        let wins = [w, x, y, z].iter().filter(|v| **v).count();
        assert_eq!(wins, 1, "회차 {round}");
        assert_eq!(s, "unknown", "상태 길은 앞 임대의 줄을 바로 열지 않는다");
        f.set(&b, "ended_at = now()").await;
    }
}

#[tokio::test]
async fn chain_follows_device_changes_only() {
    let Some(f) = fx().await else { return };
    let a = f.lease("a", &f.op1, None).await;
    let b = f.lease("b", &f.op2, Some(&a)).await;
    let c = f.lease("c", &f.op3, Some(&b)).await;
    assert_eq!(handed_from(&f.pool, &a).await, Vec::<String>::new());
    assert_eq!(handed_from(&f.pool, &c).await, vec![b.clone(), a.clone()]);
    f.approve(&f.request(&a, &sha('a')).await, true).await;
    assert!(f.check(&c, "c", &f.op3, &sha('a')).await, "두 번 이어짐");
    // 세 걸음은 없다.
    let d = f.lease("d", &f.op1, Some(&c)).await;
    assert_eq!(handed_from(&f.pool, &d).await, vec![c.clone(), b.clone()]);
    // 같은 기기에 다시 준 임대·새로 깨운 임대는 잇지 않는다.
    f.approve(&f.request(&d, &sha('a')).await, true).await;
    let same = f.lease("same", &f.op1, Some(&d)).await;
    assert!(
        !f.check(&same, "same", &f.op1, &sha('a')).await,
        "같은 기기"
    );
    f.set(&same, "ended_at = now()").await;
    let fresh = f.lease("fresh", &f.op2, None).await;
    assert!(
        !f.check(&fresh, "fresh", &f.op2, &sha('a')).await,
        "새 부름"
    );
}

#[tokio::test]
async fn place_and_principal_must_match() {
    let Some(f) = fx().await else { return };
    let a = f.lease("a", &f.op1, None).await;
    f.approve(&f.request(&a, &sha('a')).await, true).await;
    let b = f.lease("b", &f.op2, Some(&a)).await;
    let elsewhere = msg(&f.pool, &f.ch, &f.owner.id).await;
    let owner = format!("'{}'", f.owner.id);
    let other = format!("'{}'", f.other.id);
    let cause = format!("'{}'", f.cause);
    for (col, bad, good) in [
        ("principal_account_id", other.as_str(), owner.as_str()),
        ("principal_account_id", "null", owner.as_str()),
        ("thread_root_id", &format!("'{elsewhere}'"), cause.as_str()),
        (
            "cause_message_id",
            &format!("'{elsewhere}'"),
            cause.as_str(),
        ),
        ("agent_id", other.as_str(), &format!("'{}'", f.agent.id)),
    ] {
        f.set(&a, &format!("{col} = {bad}")).await;
        assert!(!f.check(&b, "b", &f.op2, &sha('a')).await, "{col} = {bad}");
        f.set(&a, &format!("{col} = {good}")).await;
    }
    // 둘 다 비어도 잇지 않는다.
    f.set(&a, "principal_account_id = null").await;
    f.set(&b, "principal_account_id = null").await;
    assert!(!f.check(&b, "b", &f.op2, &sha('a')).await, "둘 다 빔");
    f.set(&a, &format!("principal_account_id = {owner}")).await;
    f.set(&b, &format!("principal_account_id = {owner}")).await;
    assert!(f.check(&b, "b", &f.op2, &sha('a')).await, "대조군");
}

#[tokio::test]
async fn waiting_card_moves_to_the_new_device() {
    let Some(f) = fx().await else { return };
    let a = f.lease("a", &f.op1, None).await;
    let r = f.request(&a, &sha('a')).await;
    let b = f.lease("b", &f.op2, Some(&a)).await;
    // 다시 청하기 전에는 앞 기기의 카드가 안 보인다. 넘긴 기기가 물으면 옮기지 않는다.
    assert_eq!(f.state(&b, "b", &f.op2, &r).await, "unknown");
    f.ask(&f.op1, &sha('a')).await;
    assert_eq!(f.state(&b, "b", &f.op2, &r).await, "unknown", "넘긴 기기");
    let v = f.ask(&f.op2, &sha('a')).await;
    assert_eq!(v["requestId"], json!(r), "카드를 또 세우지 않는다: {v}");
    assert_eq!(f.state(&b, "b", &f.op2, &r).await, "pending");
    assert_eq!(f.state(&a, "a", &f.op1, &r).await, "unknown");
    f.approve(&r, true).await;
    assert_eq!(f.state(&b, "b", &f.op2, &r).await, "granted");
    assert_eq!(f.state(&b, "b", &f.op2, &r).await, "used");
    assert!(!f.check(&b, "b", &f.op2, &sha('a')).await);
}

#[tokio::test]
async fn card_approved_before_the_new_device_asks_or_mid_move() {
    let Some(f) = fx().await else { return };
    let a = f.lease("a", &f.op1, None).await;
    let r = f.request(&a, &sha('a')).await;
    let b = f.lease("b", &f.op2, Some(&a)).await;
    // 옮겨 묶기는 그 칸만 가진 쓰기 역할로 된다. 승인이 먼저면 옮기지 않는다.
    let h = Handed {
        lease_id: b.clone(),
        from: vec![a.clone()],
    };
    let d = json!([{ "path": FILE, "sha256": sha('a') }]).to_string();
    f.approve(&r, true).await;
    assert!(!adopt(&f.pool, &f.write, &h, &r, &d).await);
    assert!(f.check(&b, "b", &f.op2, &sha('a')).await);
    let r2 = f.request(&a, &sha('a')).await;
    assert!(adopt(&f.pool, &f.write, &h, &r2, &d).await);
    assert!(!adopt(&f.pool, &f.write, &h, &r2, &d).await, "이미 옮김");
}

/// 카드를 기다리는 사이 파일·명령이 달라졌으면 허락된 승인을 쓰지 않는다. 잰 것을 안 보내는 옛 오퍼레이터도 못 쓴다.
#[tokio::test]
async fn waited_approval_opens_only_the_approved_files() {
    let Some(f) = fx().await else { return };
    let a = f.lease("a", &f.op1, None).await;
    let r = f.request(&a, &sha('a')).await;
    let files = |c: char| json!([{ "path": FILE, "sha256": sha(c) }]);
    let cases = [
        json!({}),
        json!({ "command": CMD }),
        json!({ "files": files('a') }),
        json!({ "command": CMD, "files": [] }),
        json!({ "command": CMD, "files": files('b') }),
        json!({ "command": format!("{CMD} -A"), "files": files('a') }),
    ];
    // 기다리는 동안에는 잰 것과 상관없이 기다림이다.
    for m in &cases {
        let s = f.state_with(&a, "a", &f.op1, &r, m.clone()).await;
        assert_eq!(s, "pending", "{m}");
    }
    let g = f.approve(&r, true).await;
    for m in &cases {
        let s = f.state_with(&a, "a", &f.op1, &r, m.clone()).await;
        assert_eq!(s, "changed", "{m}");
    }
    let uses: i32 =
        sqlx::query_scalar("select use_count::int4 from command_grant where id = $1::uuid")
            .bind(&g)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(uses, 0, "막힌 물음은 승인을 쓰지 않는다");
    assert_eq!(f.state(&a, "a", &f.op1, &r).await, "granted");
    assert_eq!(f.state(&a, "a", &f.op1, &r).await, "used");
}

/// 파일이 달라진 채 다시 청하면 기다리던 카드를 가리키지 않고 새 카드가 그것을 대체한다. 같으면 카드를 또 세우지 않는다.
#[tokio::test]
async fn changed_files_raise_a_new_card() {
    let Some(f) = fx().await else { return };
    let a = f.lease("a", &f.op1, None).await;
    let first = f.ask(&f.op1, &sha('a')).await;
    let old = first["requestId"].as_str().unwrap();
    let again = f.ask(&f.op1, &sha('a')).await;
    assert_eq!(again["requestId"], json!(old), "{again}");
    let v = f.ask(&f.op1, &sha('b')).await;
    let new = v["requestId"].as_str().unwrap();
    assert_ne!(new, old, "{v}");
    let row: (String, Option<String>) = sqlx::query_as(
        "select status, superseded_by::text from permission_request where id = $1::uuid",
    )
    .bind(old)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(row, ("superseded".into(), Some(new.into())));
    let card: Value = sqlx::query_scalar(
        "select m.meta from message m join permission_request r on r.card_message_id = m.id where r.id = $1::uuid",
    )
    .bind(old)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        card["permissionRequest"]["status"],
        json!("superseded"),
        "{card}"
    );
    assert_eq!(f.state(&a, "a", &f.op1, old).await, "expired");
    assert_eq!(f.state(&a, "a", &f.op1, new).await, "pending");
}

/// 넘긴 기기가 늦게 세운 카드는 새 기기의 임대에 묶이지 않는다.
#[tokio::test]
async fn late_card_of_the_old_device_is_not_bound_to_the_new_lease() {
    let Some(f) = fx().await else { return };
    let a = f.lease("a", &f.op1, None).await;
    let b = f.lease("b", &f.op2, Some(&a)).await;
    let bound = async |v: Value| -> Option<String> {
        sqlx::query_scalar(
            "select origin_lease_id::text from permission_request where id = $1::uuid",
        )
        .bind(v["requestId"].as_str().unwrap())
        .fetch_one(&f.pool)
        .await
        .unwrap()
    };
    assert_eq!(bound(f.ask(&f.op1, &sha('a')).await).await, None);
    assert_eq!(bound(f.ask(&f.op2, &sha('b')).await).await, Some(b));
}

/// 판정기 스위치를 바꿔 가며 같은 물음을 던진다 — 상태·본문·DB 결과가 같고 1회 승인은 한 번만 쓰인다.
#[tokio::test]
async fn judge_shadow_never_changes_the_answer() {
    let Some(f) = fx().await else { return };
    harkroom_server::core::measure::enable(f.pool.clone());
    let mut results = Vec::new();
    for value in ["off", "shadow", "on"] {
        sqlx::query(
            "insert into switch_value (key, scope, value) values ('HARKROOM_JUDGE', 'all', $1) \
             on conflict (key, scope) do update set value = excluded.value",
        )
        .bind(value)
        .execute(&f.pool)
        .await
        .unwrap();
        harkroom_server::core::switches::reload(&f.pool)
            .await
            .unwrap();
        let lease = f.lease(value, &f.op1, None).await;
        let ask = async |command: &str, digest: &str| {
            let st = Arc::new(MatchState {
                read: f.pool.clone(),
                write: f.write.clone(),
            });
            let b = json!({ "leaseId": lease, "token": format!("tok-{value}"), "command": command, "cwd": "/w",
                "files": [{ "path": FILE, "sha256": digest }] });
            let mut v = body(match_route(State(st), f.who(&f.op1), req(b)).await).await;
            // 승인 id 만 회차마다 다르다.
            if let Some(o) = v.as_object_mut() {
                o.remove("grantId");
            }
            v
        };
        let mut got = vec![ask(CMD, &sha('a')).await];
        let once = f.approve(&f.request(&lease, &sha('a')).await, true).await;
        got.push(ask(CMD, &sha('b')).await);
        got.push(ask("kubectl get pods", &sha('a')).await);
        got.push(ask(CMD, &sha('a')).await);
        got.push(ask(CMD, &sha('a')).await);
        let hour = f.approve(&f.request(&lease, &sha('a')).await, false).await;
        got.push(ask(CMD, &sha('a')).await);
        got.push(ask(CMD, &sha('a')).await);
        assert_eq!(
            got.iter().map(|v| v["allow"] == true).collect::<Vec<_>>(),
            [false, false, false, true, false, true, true],
            "{value}"
        );
        let mut rows = Vec::new();
        for g in [&once, &hour] {
            let row: (i32, bool, Option<String>) = sqlx::query_as(
                "select use_count::int4, used_at is not null, bound_cwd from command_grant where id = $1::uuid",
            )
            .bind(g)
            .fetch_one(&f.pool)
            .await
            .unwrap();
            rows.push(row);
        }
        assert_eq!((rows[0].0, rows[1].0), (1, 2), "{value}");
        let audits: i64 = sqlx::query_scalar(
            "select count(*)::int8 from audit_log where action = 'permission.command_used' \
                and detail->>'grantId' in ($1, $2) and detail->>'leaseId' = $3",
        )
        .bind(&once)
        .bind(&hour)
        .bind(&lease)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        results.push((got, rows, audits));
        // 임대와 1시간 승인이 다음 회차에 남지 않게 한다.
        f.set(&lease, "ended_at = now()").await;
        sqlx::query("delete from command_grant where id in ($1::uuid, $2::uuid)")
            .bind(&once)
            .bind(&hour)
            .execute(&f.pool)
            .await
            .unwrap();
        // 기록은 답 뒤의 떼어 놓은 작업이다 — `shadow` 는 다 쌓일 때까지, `off` 는 잠깐 기다려 하나도 없는지 본다.
        let want = match value {
            "off" => 0,
            "shadow" => 7,
            _ => 14,
        };
        let mut n = -1;
        for _ in 0..50 {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            n = sqlx::query_scalar::<_, i64>(
                "select count(*)::int8 from measure_event where kind = 'judge.shadow'",
            )
            .fetch_one(&f.pool)
            .await
            .unwrap();
            if n == want {
                break;
            }
        }
        assert_eq!(n, want, "{value}");
    }
    assert_eq!(results[0], results[1]);
    // 이 명령은 어느 승인이든 둘 수 있는 줄이라 켜도 답과 쓴 수가 같다.
    assert_eq!(results[0], results[2]);
    let odd: i64 = sqlx::query_scalar(
        "select count(*)::int8 from measure_event where kind = 'judge.shadow' and detail->>'branch' in ('looser', 'stricter')",
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(odd, 0);
}
