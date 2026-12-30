//! 정의(지시문·하네스·작업 폴더·MCP·Chrome 제어·codex 샌드박스·멘션 권한)를 고칠 때의 비밀 허락(`core/grant_keep.rs`)과, 허락을 주고 다시 켜는 두 길의 로그인 확인
//! (`core/secret_grant_give.rs`)을 라우트와 실제 스키마로 본다. 쓰기는 운영 GRANT 만 가진 역할로 돈다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
mod common;

use axum::http::Method;
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::{
    agent_create, exec_key_guard, grant_keep, secret_grant_give, secrets_read,
    shared_instructions as si, shared_instructions_apply as ap,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(pool)
        .await
        .unwrap();
}

type Headers<'a> = &'a [(&'a str, &'a str)];

struct World {
    pool: PgPool,
    rw: PgPool,
    base: String,
    /// 에이전트와 비밀의 주인(소유자 역할).
    alice: String,
    /// 다른 관리자.
    boss: String,
    /// 관리자 역할의 에이전트. PAT 와 오퍼레이터 배정이 있다.
    robot: String,
}

const ALICE: &[(&str, &str)] = &[("authorization", "Bearer gk-alice")];
const BOSS: &[(&str, &str)] = &[("authorization", "Bearer gk-boss")];
const ROBOT: &[(&str, &str)] = &[("authorization", "Bearer gk-robot")];

/// 고치는 다섯 칸.
fn edits() -> [(&'static str, Value); 5] {
    [
        ("mentionPermission", json!("readonly")),
        ("instructions", json!("New text.")),
        ("harness", json!("codex")),
        ("workingDir", json!("/srv/work")),
        ("mcpServers", json!(["gk-one"])),
    ]
}

/// 기기에서 할 수 있는 일을 정하는 두 칸 — (칸, 닫힌 값, 연 값).
fn device_edits() -> [(&'static str, Value, Value); 2] {
    let open = json!({ "networkAccess": true, "writableRoots": ["/srv/repo"] });
    [
        ("chromeEnabled", json!(false), json!(true)),
        ("codexSandbox", Value::Null, open),
    ]
}

/// 사람이 고칠 수 있는 일곱 칸 — 두 칸은 여는 쪽이다.
fn all_edits() -> Vec<(&'static str, Value)> {
    let device = device_edits().map(|(field, _, open)| (field, open));
    edits().into_iter().chain(device).collect()
}

/// 같은 칸을 두 저장 길로 — 보통 저장, 공통 지시문 받기와 함께.
fn both_ways(field: &str, v: &Value) -> [Value; 2] {
    let plain = json!({ field: v });
    let mut with = plain.clone();
    with["sharedInstructions"] = json!(false);
    with["sharedInstructionsRevision"] = json!(0);
    [plain, with]
}

impl World {
    /// `keep` = 남기기 스위치.
    async fn new(keep: bool) -> Option<Self> {
        let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
            eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
            return None;
        };
        let pool = PgPool::connect(&url).await.unwrap();
        let url = std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").expect("write role");
        let rw = PgPool::connect(&url).await.unwrap();
        let need = [
            agent_create::AGENT_PATCH_PRIVILEGES,
            agent_create::AGENT_CODEX_SANDBOX_PRIVILEGES,
            ap::APPLY_PRIVILEGES,
            grant_keep::KEEP_PRIVILEGES,
            secret_grant_give::SECRET_GRANT_GIVE_PRIVILEGES,
        ]
        .concat();
        let missing = harkroom_server::write::missing_in(&rw, &need, &[])
            .await
            .unwrap();
        assert!(missing.is_empty(), "{missing:?}");
        if keep {
            grant_keep::enable();
        }
        si::enable_writes();
        let auth = || AuthPools {
            read: pool.clone(),
            write: Some(pool.clone()),
        };
        let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
        let trust = Arc::new(harkroom_server::trust_proxy::TrustProxy::None);
        let shared = si::routes(
            si::SharedInstructionsState {
                write: rw.clone(),
                trust: trust.clone(),
            },
            auth(),
            cors.clone(),
        )
        .router;
        let app = agent_create::routes(
            agent_create::AgentCreateState {
                pool: pool.clone(),
                write: None,
                patch_write: Some(rw.clone()),
                patch_rename: false,
                patch_disable: false,
                patch_codex_sandbox: true,
                trust: trust.clone(),
            },
            auth(),
            cors.clone(),
        )
        .router
        .merge(
            secret_grant_give::routes(
                secrets_read::SecretsReadState {
                    read: pool.clone(),
                    write: rw.clone(),
                    trust,
                },
                auth(),
                cors,
            )
            .router,
        )
        .merge(shared);
        let base = format!("http://{}", common::serve(app).await);
        let mut ids = vec![];
        for (h, kind, role) in [
            ("gk-alice", "human", "owner"),
            ("gk-boss", "human", "admin"),
            ("gk-robot", "agent", "admin"),
        ] {
            ids.push(
                one(
                    &pool,
                    "insert into account(handle, display_name, kind, login_id, role, is_admin) \
                     values ($1, $1, $2, case when $2 = 'human' then $1 end, $3, true) returning id::text",
                    &[h, kind, role],
                )
                .await,
            );
        }
        let [alice, boss, robot] = <[String; 3]>::try_from(ids).unwrap();
        for (who, token) in [(&alice, "gk-alice"), (&boss, "gk-boss")] {
            one(
                &pool,
                "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day') returning 'ok'",
                &[&hash_token(token), who],
            )
            .await;
        }
        // 에이전트의 토큰, 그리고 사람 앞으로 만든 토큰(통하지 않아야 한다).
        for (who, token) in [(&robot, "gk-robot"), (&alice, "gk-alice-pat")] {
            one(
                &pool,
                "insert into pat(token_hash, account_id, label) values ($1, $2::uuid, 't') returning 'ok'",
                &[&hash_token(token), who],
            )
            .await;
        }
        let op = one(
            &pool,
            "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, 'gk', $2) returning id::text",
            &[&alice, &hash_token("hkop_gk")],
        )
        .await;
        one(
            &pool,
            "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid) returning 'ok'",
            &[&robot, &op, &alice],
        )
        .await;
        run(
            &pool,
            "insert into mcp_server(name, credential_kind) values ('gk-one', 'community')",
        )
        .await;
        Some(World {
            pool,
            rw,
            base,
            alice,
            boss,
            robot,
        })
    }

    async fn agent(&self, handle: &str) -> String {
        let id = one(
            &self.pool,
            "insert into account(handle, display_name, kind, role) values ($1, $1, 'agent', 'member') returning id::text",
            &[handle],
        )
        .await;
        one(
            &self.pool,
            "insert into agent_config(account_id, owner_account_id, instructions) values ($1::uuid, $2::uuid, 'Old text.') returning 'ok'",
            &[&id, &self.alice],
        )
        .await;
        id
    }

    /// 비밀과 그 허락 — (비밀 id, 허락 id).
    async fn grant(&self, owner: &str, agent: &str) -> (String, String) {
        let s = one(
            &self.pool,
            "insert into secret(name, kind, owner_account_id) values ('gk-' || gen_random_uuid(), 'text', $1::uuid) returning id::text",
            &[owner],
        )
        .await;
        let g = one(
            &self.pool,
            "insert into secret_grant(secret_id, agent_id, granted_by) values ($1::uuid, $2::uuid, $3::uuid) returning id::text",
            &[&s, agent, owner],
        )
        .await;
        (s, g)
    }

    async fn live(&self, grant: &str) -> bool {
        one(
            &self.pool,
            "select (suspended_at is null)::text from secret_grant where id = $1::uuid",
            &[grant],
        )
        .await
            == "true"
    }

    async fn audits(&self, agent: &str) -> i64 {
        sqlx::query_scalar(
            "select count(*) from audit_log where action = 'secret.grant.suspended' and target = $1",
        )
        .bind(agent)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// 화면이 보여 주는 마지막 정지 기록의 시각.
    async fn last_change(&self, agent: &str) -> String {
        one(
            &self.pool,
            "select to_char(max(at) at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') from audit_log \
              where action = 'secret.grant.suspended' and target = $1",
            &[agent],
        )
        .await
    }

    async fn call(
        &self,
        m: Method,
        path: &str,
        who: &[(&str, &str)],
        body: &Value,
    ) -> (u16, Value) {
        let mut h = vec![("content-type", "application/json")];
        h.extend_from_slice(who);
        let (s, _, b) = common::send(&self.base, m, path, &h, &body.to_string()).await;
        (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    async fn patch(&self, agent: &str, who: &[(&str, &str)], body: &Value) -> (u16, Value) {
        let path = format!("/accounts/agents/{agent}");
        self.call(Method::PATCH, &path, who, body).await
    }

    async fn reapprove(
        &self,
        ids: &(String, String),
        who: &[(&str, &str)],
        seen: Option<&str>,
    ) -> (u16, Value) {
        let path = format!("/secrets/{}/grants/{}/reapprove", ids.0, ids.1);
        self.call(Method::POST, &path, who, &json!({ "seenChangedAt": seen }))
            .await
    }

    /// 이 DB 에서 advisory 잠금을 기다리는 연결이 `n` 개가 될 때까지.
    async fn waiting(&self, n: i64) {
        self.waiting_for("advisory", n).await;
    }

    async fn waiting_for(&self, kind: &str, n: i64) {
        for _ in 0..200 {
            let now: i64 = sqlx::query_scalar(
                "select count(*) from pg_locks where locktype = $1 and not granted \
                    and database = (select oid from pg_database where datname = current_database())",
            )
            .bind(kind)
            .fetch_one(&self.pool)
            .await
            .unwrap();
            if now >= n {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("no {n} waiters");
    }

    /// 공통 지시문을 받는 에이전트.
    async fn receiver(&self, handle: &str) -> String {
        let id = self.agent(handle).await;
        one(
            &self.pool,
            "update agent_config set shared_instructions = true where account_id = $1::uuid returning 'ok'",
            &[&id],
        )
        .await;
        id
    }

    /// 공통 지시문을 바꾸는 두 요청 — 새 판 저장과 받기 끄기. 미리보기의 확인 표를 붙인 (경로, 본문).
    async fn shared_edits(&self, agent: &str, base: i64) -> [(&'static str, Value); 2] {
        let save = json!({ "body": format!("Shared {base}."), "baseRevision": base });
        let off =
            json!({ "receivers": [{ "agentId": agent, "receive": false }], "baseRevision": base });
        let mut out = [
            ("/shared-instructions", save),
            ("/shared-instructions/receivers", off),
        ];
        for (_, body) in &mut out {
            let path = "/shared-instructions/preview";
            let (s, p) = self.call(Method::POST, path, BOSS, body).await;
            assert_eq!(s, 200, "{p}");
            body["token"] = p["token"].clone();
        }
        out
    }

    /// 새 판 하나를 저장하고 그 판 번호를 돌려준다.
    async fn publish(&self, agent: &str) -> i64 {
        let base: i64 = sqlx::query_scalar(
            "select coalesce(max(revision), 0)::bigint from shared_instructions_revision",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let [(path, body), _] = self.shared_edits(agent, base).await;
        assert_eq!(self.call(Method::PUT, path, BOSS, &body).await.0, 200);
        base + 1
    }
}

fn code(v: &Value) -> &str {
    v["error"]["code"].as_str().unwrap_or_default()
}

/// 관리자 역할 에이전트로 선 오퍼레이터 요청의 헤더.
fn as_operator(robot: &str) -> [(&str, &str); 2] {
    [
        ("authorization", "Bearer hkop_gk"),
        ("x-harkroom-agent", robot),
    ]
}

/// 1 — 주인이 고치면 본인 비밀의 허락만 남는다. 일곱 칸 모두, 두 저장 길 모두.
#[tokio::test]
async fn the_owners_edit_keeps_only_their_own_secrets() {
    let Some(w) = World::new(true).await else {
        return;
    };
    for (field, v) in all_edits() {
        for (i, body) in both_ways(field, &v).iter().enumerate() {
            let bot = w.agent(&format!("gk-a-{}-{i}", field.to_lowercase())).await;
            let mine = w.grant(&w.alice, &bot).await.1;
            let foreign = w.grant(&w.boss, &bot).await.1;
            let (s, view) = w.patch(&bot, ALICE, body).await;
            assert_eq!((s, &view[field]), (200, &v), "{body}");
            assert!(w.live(&mine).await, "{body}");
            assert!(!w.live(&foreign).await, "{body}");
            assert_eq!(w.audits(&bot).await, 1, "{body}");
            let d = one(
                &w.pool,
                "select detail::text from audit_log where action = 'secret.grant.suspended' and target = $1",
                &[&bot],
            )
            .await;
            let d: Value = serde_json::from_str(&d).unwrap();
            assert_eq!(
                (&d["fields"], &d["suspended"]),
                (&json!([field]), &json!(1))
            );
        }
    }
    // 멈춘 것이 없으면 정지 감사도 없다. 정의가 아닌 칸은 아무것도 멈추지 않는다.
    let bot = w.agent("gk-a-clean").await;
    let mine = w.grant(&w.alice, &bot).await.1;
    let foreign = w.grant(&w.boss, &bot).await.1;
    w.patch(&bot, BOSS, &json!({ "displayName": "Name" })).await;
    assert!(w.live(&mine).await && w.live(&foreign).await);
    assert_eq!(w.audits(&bot).await, 0);
}

/// 2 — 다른 관리자, 관리자 역할 에이전트의 토큰, 오퍼레이터가 고치면 모두 정지한다.
#[tokio::test]
async fn edits_by_anyone_else_suspend_everything() {
    let Some(w) = World::new(true).await else {
        return;
    };
    let op = as_operator(&w.robot);
    for (field, v) in edits() {
        for (n, who) in [("boss", BOSS), ("robot", ROBOT), ("op", &op[..])] {
            for (i, body) in both_ways(field, &v).iter().enumerate() {
                let bot = w
                    .agent(&format!("gk-b-{}-{n}-{i}", field.to_lowercase()))
                    .await;
                let mine = w.grant(&w.alice, &bot).await.1;
                let theirs = w.grant(&w.boss, &bot).await.1;
                let (s, r) = w.patch(&bot, who, body).await;
                if i == 1 && n != "boss" {
                    // 받기는 사람의 세션만 바꾼다 — 요청이 통째로 거절되어 정의도 그대로다.
                    assert_eq!((s, code(&r)), (403, "human_session_required"));
                    assert!(w.live(&mine).await && w.live(&theirs).await);
                    continue;
                }
                assert_eq!(s, 200, "{n} {body} {r}");
                assert!(!w.live(&mine).await, "{n} {body}");
                assert!(!w.live(&theirs).await, "{n} {body}");
                assert_eq!(w.audits(&bot).await, 1, "{n} {body}");
            }
        }
    }
}

/// 3 — 주인 칸이 바뀌면 주인이 고쳤어도 모두 정지한다.
#[tokio::test]
async fn changing_the_owner_suspends_everything() {
    let Some(w) = World::new(true).await else {
        return;
    };
    for (i, body) in [
        json!({ "ownerAccountId": w.boss }),
        json!({ "ownerAccountId": w.boss, "instructions": "New text." }),
        json!({ "ownerAccountId": null }),
    ]
    .iter()
    .enumerate()
    {
        let bot = w.agent(&format!("gk-c-{i}")).await;
        let mine = w.grant(&w.alice, &bot).await.1;
        let theirs = w.grant(&w.boss, &bot).await.1;
        let mut with = body.clone();
        with["sharedInstructions"] = json!(false);
        with["sharedInstructionsRevision"] = json!(0);
        assert_eq!(w.patch(&bot, ALICE, &with).await.0, 400);
        assert!(w.live(&mine).await && w.live(&theirs).await);
        assert_eq!(w.patch(&bot, ALICE, body).await.0, 200);
        assert!(!w.live(&mine).await && !w.live(&theirs).await, "{body}");
    }
    // 같은 주인을 다시 보내는 것은 바꾸기가 아니다.
    let bot = w.agent("gk-c-same").await;
    let mine = w.grant(&w.alice, &bot).await.1;
    let same = json!({ "ownerAccountId": w.alice, "instructions": "New text." });
    assert_eq!(w.patch(&bot, ALICE, &same).await.0, 200);
    assert!(w.live(&mine).await);
}

/// 4 — 관리자가 고쳐 멈춘 허락은 주인이 다시 고쳐도 멈춰 있고, 그 사이 본 시각으로는 다시 승인되지 않는다.
#[tokio::test]
async fn an_owner_edit_never_revives_a_suspended_grant() {
    let Some(w) = World::new(true).await else {
        return;
    };
    for (i, body) in both_ways("instructions", &json!("Owner text."))
        .iter()
        .enumerate()
    {
        let bot = w.agent(&format!("gk-d-{i}")).await;
        let mine = w.grant(&w.alice, &bot).await;
        let by_boss = json!({ "instructions": "Admin text." });
        assert_eq!(w.patch(&bot, BOSS, &by_boss).await.0, 200);
        let seen = w.last_change(&bot).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        assert_eq!(w.patch(&bot, ALICE, body).await.0, 200);
        assert!(!w.live(&mine.1).await);
        // 이번에 멈춘 것이 0 이어도 기록은 남는다.
        assert_eq!(w.audits(&bot).await, 2);
        let (s, v) = w.reapprove(&mine, ALICE, Some(&seen)).await;
        assert_eq!((s, code(&v)), (409, "changed_since"));
        assert!(!w.live(&mine.1).await);
        let now = w.last_change(&bot).await;
        assert_eq!(w.reapprove(&mine, ALICE, Some(&now)).await.0, 200);
        assert!(w.live(&mine.1).await);
    }
}

/// 5 — 정지나 그 감사를 못 쓰면 MCP 목록·Chrome 제어·codex 샌드박스까지 정의 변경이 되돌아간다.
#[tokio::test]
async fn a_failed_suspension_or_audit_rolls_the_edit_back() {
    let Some(w) = World::new(true).await else {
        return;
    };
    let state = "select concat_ws('|', c.instructions, c.working_dir, c.shared_instructions, \
           c.mention_permission, c.chrome_enabled, c.codex_sandbox, \
           (select count(*) from agent_mcp_server m where m.agent_id = c.account_id)) \
         from agent_config c where c.account_id = $1::uuid";
    for (i, (table, check)) in [
        ("audit_log", "action <> 'secret.grant.suspended'"),
        ("secret_grant", "suspended_at is null"),
    ]
    .into_iter()
    .enumerate()
    {
        run(
            &w.pool,
            &format!("alter table {table} add constraint gk_block check ({check}) not valid"),
        )
        .await;
        for (j, mut body) in both_ways("mcpServers", &json!(["gk-one"]))
            .into_iter()
            .enumerate()
        {
            body["instructions"] = json!("New text.");
            body["workingDir"] = json!("/srv/work");
            body["mentionPermission"] = json!("readonly");
            for (field, _, open) in device_edits() {
                body[field] = open;
            }
            let bot = w.agent(&format!("gk-e-{i}-{j}")).await;
            let mine = w.grant(&w.alice, &bot).await.1;
            assert_eq!(w.patch(&bot, BOSS, &body).await.0, 500, "{table} {body}");
            assert_eq!(one(&w.pool, state, &[&bot]).await, "Old text.|auto|f|0");
            assert!(w.live(&mine).await);
        }
        run(
            &w.pool,
            &format!("alter table {table} drop constraint gk_block"),
        )
        .await;
    }
}

/// 6 — 주인과 관리자가 동시에 저장해도 관리자의 변경은 정지를 남긴다. 앞뒤 값은 줄을 선 뒤에 읽는다.
#[tokio::test]
async fn concurrent_saves_still_suspend_for_the_admins_change() {
    let Some(w) = World::new(true).await else {
        return;
    };
    for i in 0..6 {
        let bot = w.agent(&format!("gk-f-{i}")).await;
        let mine = w.grant(&w.alice, &bot).await.1;
        let mut held = w.pool.begin().await.unwrap();
        grant_keep::lock(&mut held, &bot).await.unwrap();
        let by_alice = json!({ "instructions": "Owner text." });
        let by_boss = json!({ "workingDir": "/srv/admin" });
        let release = async {
            w.waiting(2).await;
            held.commit().await.unwrap();
        };
        let (a, b, ()) = tokio::join!(
            w.patch(&bot, ALICE, &by_alice),
            w.patch(&bot, BOSS, &by_boss),
            release
        );
        assert_eq!((a.0, b.0), (200, 200));
        assert!(!w.live(&mine).await);
        assert!(w.audits(&bot).await >= 1);
    }

    // 관리자가 보낸 값이 요청 때의 값과 같았어도, 앞에 선 저장이 바꾼 뒤라면 관리자의 변경이다.
    for (i, body) in both_ways("instructions", &json!("Old text."))
        .iter()
        .enumerate()
    {
        let bot = w.agent(&format!("gk-f-late-{i}")).await;
        let mine = w.grant(&w.alice, &bot).await.1;
        let mut held = w.pool.begin().await.unwrap();
        grant_keep::lock(&mut held, &bot).await.unwrap();
        let release = async {
            w.waiting(1).await;
            sqlx::query(
                "update agent_config set instructions = 'Owner text.' where account_id = $1::uuid",
            )
            .bind(&bot)
            .execute(&mut *held)
            .await
            .unwrap();
            held.commit().await.unwrap();
        };
        let (r, ()) = tokio::join!(w.patch(&bot, BOSS, body), release);
        assert_eq!((r.0, &r.1["instructions"]), (200, &json!("Old text.")));
        assert!(!w.live(&mine).await, "{body}");
    }

    // 다시 승인도 줄을 선다 — 기다리는 사이 정의가 또 바뀌었으면 풀지 않는다.
    let bot = w.agent("gk-f-again").await;
    let mine = w.grant(&w.alice, &bot).await;
    let by_boss = json!({ "instructions": "Admin text." });
    assert_eq!(w.patch(&bot, BOSS, &by_boss).await.0, 200);
    let seen = w.last_change(&bot).await;
    let mut held = w.pool.begin().await.unwrap();
    grant_keep::lock(&mut held, &bot).await.unwrap();
    let release = async {
        w.waiting(1).await;
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        sqlx::query("insert into audit_log(action, target) values ('secret.grant.suspended', $1)")
            .bind(&bot)
            .execute(&mut *held)
            .await
            .unwrap();
        held.commit().await.unwrap();
    };
    let ((s, v), ()) = tokio::join!(w.reapprove(&mine, ALICE, Some(&seen)), release);
    assert_eq!((s, code(&v)), (409, "state_changed"));
    assert!(!w.live(&mine.1).await);
}

/// 7 — 남기기의 권한이 모자라면 옛 규칙(전부 정지)이다. 「키 넣기」의 지킴은 따로 켜진다.
#[tokio::test]
async fn without_the_privileges_the_old_rule_applies() {
    let Some(w) = World::new(false).await else {
        return;
    };
    let role: String = sqlx::query_scalar("select current_user::text")
        .fetch_one(&w.rw)
        .await
        .unwrap();
    let missing = async || {
        harkroom_server::write::missing_in(&w.rw, grant_keep::KEEP_PRIVILEGES, &[])
            .await
            .unwrap()
    };
    assert!(missing().await.is_empty());
    run(&w.pool, &format!("revoke pg_read_all_data from \"{role}\"")).await;
    assert!(!missing().await.is_empty());
    run(&w.pool, &format!("grant pg_read_all_data to \"{role}\"")).await;

    exec_key_guard::enable();
    assert!(exec_key_guard::enabled() && !grant_keep::enabled());
    for (field, v) in all_edits() {
        for (i, body) in both_ways(field, &v).iter().enumerate() {
            let bot = w.agent(&format!("gk-g-{}-{i}", field.to_lowercase())).await;
            let mine = w.grant(&w.alice, &bot).await;
            // 「키 넣기」 비밀도 예외가 아니다.
            one(
                &w.pool,
                "update secret set exec_entered = true where id = $1::uuid returning 'ok'",
                &[&mine.0],
            )
            .await;
            assert_eq!(w.patch(&bot, ALICE, body).await.0, 200);
            assert!(!w.live(&mine.1).await, "{body}");
        }
    }
}

/// 8 — 새 하네스의 자격 줄을 더하면 주인이 했어도 그대로 정지한다(DB 트리거).
#[tokio::test]
async fn a_line_with_a_new_harness_still_suspends() {
    let Some(w) = World::new(true).await else {
        return;
    };
    let bot = w.agent("gk-h").await;
    let mine = w.grant(&w.alice, &bot).await.1;
    let line = "with c as (insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name, owner_account_id) \
           select 'gk-' || $2, 'pool', array[$2], id, $2, 'gk-pool-' || $2, owner_account_id from operator limit 1 returning id) \
         insert into agent_exec_credential(agent_id, credential_id, position) \
           select $1::uuid, id, case when $2 = 'codex' then 1 else 0 end from c returning 'ok'";
    one(&w.pool, line, &[&bot, "claude-code"]).await;
    assert!(w.live(&mine).await);
    one(&w.pool, line, &[&bot, "codex"]).await;
    assert!(!w.live(&mine).await);
}

/// 9 — 다시 승인과 허락 주기는 비밀 주인의 로그인 세션만 된다. 사람 앞으로 만든 토큰은 계정으로 서지도 않는다.
#[tokio::test]
async fn only_the_secret_owners_session_grants_and_reapproves() {
    let Some(w) = World::new(true).await else {
        return;
    };
    let bot = w.agent("gk-i").await;
    let mine = w.grant(&w.alice, &bot).await;
    let by_boss = json!({ "instructions": "Admin text." });
    assert_eq!(w.patch(&bot, BOSS, &by_boss).await.0, 200);
    let seen = w.last_change(&bot).await;
    let give = json!({ "agentId": bot, "operator": "any" });
    let put = format!("/secrets/{}/grants", mine.0);
    let op = as_operator(&w.robot);
    let refused: [(Headers<'_>, u16, &str); 6] = [
        (BOSS, 403, "owner_only"),
        (ROBOT, 403, "forbidden"),
        (&op, 403, "forbidden"),
        (&op[..1], 401, "unauthorized"),
        (
            &[("authorization", "Bearer gk-alice-pat")],
            401,
            "unauthorized",
        ),
        (&[], 401, "unauthorized"),
    ];
    for (who, status, want) in refused {
        let (s, v) = w.reapprove(&mine, who, Some(&seen)).await;
        assert_eq!((s, code(&v)), (status, want), "reapprove {who:?}");
        let (s, v) = w.call(Method::PUT, &put, who, &give).await;
        assert_eq!((s, code(&v)), (status, want), "give {who:?}");
        assert!(!w.live(&mine.1).await, "{who:?}");
    }
    assert_eq!(w.reapprove(&mine, ALICE, Some(&seen)).await.0, 200);
    assert!(w.live(&mine.1).await);
    // 살아 있는 허락은 다시 줄 수 있다.
    assert_eq!(w.call(Method::PUT, &put, ALICE, &give).await.0, 200);
    assert!(w.live(&mine.1).await);
}

/// 10 — Chrome 제어와 codex 샌드박스도 같은 규칙이다. 열든 닫든 남이 바꾸면 모두 정지하고, 주인이 바꾸면 본인 비밀만 남는다.
/// 같은 값을 다시 저장하면 누가 해도 아무것도 멈추지 않는다.
#[tokio::test]
async fn chrome_and_codex_sandbox_follow_the_same_rule() {
    let Some(w) = World::new(true).await else {
        return;
    };
    let op = as_operator(&w.robot);
    let people = [
        ("alice", ALICE),
        ("boss", BOSS),
        ("robot", ROBOT),
        ("op", &op[..]),
    ];
    for (f, (field, closed, open)) in device_edits().into_iter().enumerate() {
        for (d, (from, to)) in [(&closed, &open), (&open, &closed)].into_iter().enumerate() {
            for (n, who) in people {
                let bot = w.agent(&format!("gk-j-{f}-{d}-{n}")).await;
                assert_eq!(w.patch(&bot, ALICE, &json!({ field: from })).await.0, 200);
                let mine = w.grant(&w.alice, &bot).await.1;
                let theirs = w.grant(&w.boss, &bot).await.1;
                let at = format!("{n} {field} {from} -> {to}");
                let human = n == "alice" || n == "boss";

                // 같은 값 — 사람 아닌 쪽은 여는 값을 다시 보내는 것도 거절된다.
                let (s, r) = w.patch(&bot, who, &json!({ field: from })).await;
                let refused = !human && *from == open;
                assert_eq!(s, if refused { 403 } else { 200 }, "{at} {r}");
                assert!(w.live(&mine).await && w.live(&theirs).await, "{at}");
                assert_eq!(w.audits(&bot).await, 0, "{at}");

                let (s, r) = w.patch(&bot, who, &json!({ field: to })).await;
                if !human && *to == open {
                    assert_eq!(s, 403, "{at} {r}");
                    assert!(w.live(&mine).await && w.live(&theirs).await, "{at}");
                    continue;
                }
                assert_eq!((s, &r[field]), (200, to), "{at}");
                assert_eq!(w.live(&mine).await, n == "alice", "{at}");
                assert!(!w.live(&theirs).await, "{at}");
                assert_eq!(w.audits(&bot).await, 1, "{at}");
            }
        }
    }

    // 다른 정의 칸과 한 번에 저장해도 같다.
    for (n, who) in [("alice", ALICE), ("boss", BOSS)] {
        let bot = w.agent(&format!("gk-j-mixed-{n}")).await;
        let mine = w.grant(&w.alice, &bot).await.1;
        let theirs = w.grant(&w.boss, &bot).await.1;
        let body = json!({ "instructions": "New text.", "chromeEnabled": true });
        assert_eq!(w.patch(&bot, who, &body).await.0, 200);
        assert_eq!(w.live(&mine).await, n == "alice");
        assert!(!w.live(&theirs).await);
    }
}

/// 11 — 두 칸도 줄을 선 뒤의 값과 견준다. 요청 때의 값과 같아도 앞에 선 저장이 바꿨으면 관리자의 변경이다.
#[tokio::test]
async fn chrome_and_codex_sandbox_compare_after_the_lock() {
    let Some(w) = World::new(true).await else {
        return;
    };
    for (i, (field, closed, _)) in device_edits().into_iter().enumerate() {
        let bot = w.agent(&format!("gk-k-{i}")).await;
        let mine = w.grant(&w.alice, &bot).await.1;
        let mut held = w.pool.begin().await.unwrap();
        grant_keep::lock(&mut held, &bot).await.unwrap();
        let release = async {
            w.waiting(1).await;
            sqlx::query(
                "update agent_config set chrome_enabled = true, codex_sandbox = '{\"networkAccess\": true}' \
                  where account_id = $1::uuid",
            )
            .bind(&bot)
            .execute(&mut *held)
            .await
            .unwrap();
            held.commit().await.unwrap();
        };
        let body = json!({ field: closed });
        let (r, ()) = tokio::join!(w.patch(&bot, BOSS, &body), release);
        assert_eq!((r.0, &r.1[field]), (200, &closed));
        assert!(!w.live(&mine).await, "{field}");
    }
}

/// 12 — 멘션 권한도 같은 규칙이다. 넓히든 좁히든 같고, 같은 값이면 누가 저장해도 멈추지 않는다. 앞에 선 저장 뒤의 값과 견준다.
#[tokio::test]
async fn mention_permission_follows_the_same_rule() {
    let Some(w) = World::new(true).await else {
        return;
    };
    let op = as_operator(&w.robot);
    for (d, (from, to)) in [("auto", "readonly"), ("readonly", "auto")]
        .into_iter()
        .enumerate()
    {
        for (n, who) in [
            ("alice", ALICE),
            ("boss", BOSS),
            ("robot", ROBOT),
            ("op", &op[..]),
        ] {
            let bot = w.agent(&format!("gk-l-{d}-{n}")).await;
            let body = json!({ "mentionPermission": from });
            assert_eq!(w.patch(&bot, ALICE, &body).await.0, 200);
            let mine = w.grant(&w.alice, &bot).await.1;
            let theirs = w.grant(&w.boss, &bot).await.1;
            assert_eq!(w.patch(&bot, who, &body).await.0, 200);
            assert!(w.live(&mine).await && w.live(&theirs).await, "{n} {from}");
            assert_eq!(w.audits(&bot).await, 0);

            let body = json!({ "mentionPermission": to });
            let (s, r) = w.patch(&bot, who, &body).await;
            assert_eq!((s, &r["mentionPermission"]), (200, &json!(to)));
            assert_eq!(w.live(&mine).await, n == "alice", "{n} {to}");
            assert!(!w.live(&theirs).await, "{n} {to}");
            assert_eq!(w.audits(&bot).await, 1);
        }
    }

    let bot = w.agent("gk-l-late").await;
    let mine = w.grant(&w.alice, &bot).await.1;
    let mut held = w.pool.begin().await.unwrap();
    grant_keep::lock(&mut held, &bot).await.unwrap();
    let release = async {
        w.waiting(1).await;
        sqlx::query(
            "update agent_config set mention_permission = 'readonly' where account_id = $1::uuid",
        )
        .bind(&bot)
        .execute(&mut *held)
        .await
        .unwrap();
        held.commit().await.unwrap();
    };
    let body = json!({ "mentionPermission": "auto" });
    let (r, ()) = tokio::join!(w.patch(&bot, BOSS, &body), release);
    assert_eq!(r.0, 200);
    assert!(!w.live(&mine).await);
}

/// 13 — 받기와 함께 저장하다 공통 지시문의 판이 어긋나면(409) 아무 칸도 바뀌지 않는다. 요청 때 이미 어긋났든 줄을 선 사이 어긋났든 같다.
#[tokio::test]
async fn a_revision_conflict_leaves_every_field_as_it_was() {
    let Some(w) = World::new(true).await else {
        return;
    };
    let state = "select concat_ws('|', instructions, mention_permission, chrome_enabled, codex_sandbox, shared_instructions) \
         from agent_config where account_id = $1::uuid";
    let bot = w.agent("gk-m").await;
    let mine = w.grant(&w.alice, &bot).await.1;
    let mut body = json!({ "mentionPermission": "readonly", "sharedInstructions": false });
    for (field, _, open) in device_edits() {
        body[field] = open;
    }
    body["sharedInstructionsRevision"] = json!(7);
    let (s, r) = w.patch(&bot, BOSS, &body).await;
    assert_eq!((s, code(&r)), (409, "revision_conflict"));
    assert_eq!(one(&w.pool, state, &[&bot]).await, "Old text.|auto|f");

    body["sharedInstructionsRevision"] = json!(0);
    let mut held = w.pool.begin().await.unwrap();
    grant_keep::lock(&mut held, &bot).await.unwrap();
    let release = async {
        w.waiting(1).await;
        sqlx::query("insert into shared_instructions_revision(revision, body, author_id) values (1, 'x', $1::uuid)")
            .bind(&w.boss)
            .execute(&mut *held)
            .await
            .unwrap();
        held.commit().await.unwrap();
    };
    let ((s, r), ()) = tokio::join!(w.patch(&bot, BOSS, &body), release);
    assert_eq!((s, code(&r)), (409, "revision_conflict"));
    assert_eq!(one(&w.pool, state, &[&bot]).await, "Old text.|auto|f");
    assert!(w.live(&mine).await);
    assert_eq!(w.audits(&bot).await, 0);
}

/// 14 — 허락 주기는 멈춘 허락에 409 다. 채널이나 기기를 달리해도 같고, 거두면 새로 줄 수 있다.
#[tokio::test]
async fn giving_a_paused_grant_is_refused() {
    let Some(w) = World::new(true).await else {
        return;
    };
    let room = one(
        &w.pool,
        "insert into channel(name, kind, visibility) values ('gk-room', 'standard', 'public') returning id::text",
        &[],
    )
    .await;
    let bot = w.agent("gk-n").await;
    let mine = w.grant(&w.alice, &bot).await;
    let put = format!("/secrets/{}/grants", mine.0);
    let all = json!({ "agentId": bot, "operator": "any" });
    let in_room = json!({ "agentId": bot, "operator": "any", "channelId": room });
    let by_boss = json!({ "instructions": "Admin text." });
    assert_eq!(w.patch(&bot, BOSS, &by_boss).await.0, 200);
    let rows = "select count(*)::text from secret_grant where secret_id = $1::uuid";
    for body in [&all, &in_room] {
        let (s, v) = w.call(Method::PUT, &put, ALICE, body).await;
        assert_eq!((s, code(&v)), (409, "grant_suspended"), "{body}");
        assert!(!w.live(&mine.1).await);
        assert_eq!(one(&w.pool, rows, &[&mine.0]).await, "1");
    }
    // 같은 에이전트의 다른 비밀, 같은 비밀의 다른 에이전트는 막지 않는다.
    let other = w.agent("gk-n-other").await;
    let body = json!({ "agentId": other, "operator": "any" });
    assert_eq!(w.call(Method::PUT, &put, ALICE, &body).await.0, 200);
    let fresh = w.grant(&w.alice, &other).await.0;
    let path = format!("/secrets/{fresh}/grants");
    assert_eq!(w.call(Method::PUT, &path, ALICE, &all).await.0, 200);

    one(
        &w.pool,
        "delete from secret_grant where id = $1::uuid returning 'ok'",
        &[&mine.1],
    )
    .await;
    for body in [&all, &in_room] {
        assert_eq!(w.call(Method::PUT, &put, ALICE, body).await.0, 200);
    }

    // 주기가 줄을 선 사이 멈췄어도 같다.
    let bot = w.agent("gk-n-late").await;
    let mine = w.grant(&w.alice, &bot).await;
    let put = format!("/secrets/{}/grants", mine.0);
    let mut held = w.pool.begin().await.unwrap();
    grant_keep::lock(&mut held, &bot).await.unwrap();
    let release = async {
        w.waiting(1).await;
        sqlx::query("update secret_grant set suspended_at = now(), suspend_reason = 'x' where id = $1::uuid")
            .bind(&mine.1)
            .execute(&mut *held)
            .await
            .unwrap();
        held.commit().await.unwrap();
    };
    let body = json!({ "agentId": bot, "operator": "any" });
    let ((s, v), ()) = tokio::join!(w.call(Method::PUT, &put, ALICE, &body), release);
    assert_eq!((s, code(&v)), (409, "grant_suspended"));
    assert!(!w.live(&mine.1).await);
}

/// 15 — 공통 지시문 저장과 받기 바꾸기도 다시 승인과 줄을 선다. 저장이 끝나기 앞에 본 시각으로는 풀리지 않는다.
#[tokio::test]
async fn shared_instruction_saves_line_up_with_reapproval() {
    let Some(w) = World::new(true).await else {
        return;
    };
    for i in 0..2 {
        let bot = w.receiver(&format!("gk-o-{i}")).await;
        let base = w.publish(&bot).await;
        let mine = w.grant(&w.alice, &bot).await;
        let by_boss = json!({ "instructions": "Admin text." });
        assert_eq!(w.patch(&bot, BOSS, &by_boss).await.0, 200);
        let seen = w.last_change(&bot).await;
        let before = w.audits(&bot).await;
        let (path, body) = w.shared_edits(&bot, base).await[i].clone();
        // 저장을 정지 뒤·감사 앞에 세워 둔다.
        let mut held = w.pool.begin().await.unwrap();
        sqlx::query("lock table audit_log in share mode")
            .execute(&mut *held)
            .await
            .unwrap();
        let again = async {
            w.waiting_for("relation", 1).await;
            let release = async {
                w.waiting(1).await;
                held.commit().await.unwrap();
            };
            tokio::join!(w.reapprove(&mine, ALICE, Some(&seen)), release).0
        };
        let (saved, (s, v)) = tokio::join!(w.call(Method::PUT, path, BOSS, &body), again);
        assert_eq!(saved.0, 200, "{path} {}", saved.1);
        assert_eq!((s, code(&v)), (409, "state_changed"), "{path}");
        assert!(!w.live(&mine.1).await, "{path}");
        assert_eq!(w.audits(&bot).await, before + 1);
    }
}

/// 16 — 공통 지시문 저장이 줄을 선 사이 허락이 늘면, 화면이 본 영향과 달라 저장이 거절된다.
#[tokio::test]
async fn a_shared_save_counts_grants_after_the_lock() {
    let Some(w) = World::new(true).await else {
        return;
    };
    for i in 0..2 {
        let bot = w.receiver(&format!("gk-p-{i}")).await;
        let base = w.publish(&bot).await;
        let (path, body) = w.shared_edits(&bot, base).await[i].clone();
        let mut held = w.pool.begin().await.unwrap();
        grant_keep::lock(&mut held, &bot).await.unwrap();
        let release = async {
            w.waiting(1).await;
            let late = w.grant(&w.alice, &bot).await.1;
            held.commit().await.unwrap();
            late
        };
        let ((s, v), late) = tokio::join!(w.call(Method::PUT, path, BOSS, &body), release);
        assert_eq!((s, code(&v)), (409, "preview_stale"), "{path}");
        assert!(w.live(&late).await);
    }
}

/// 17 — 정의 저장·공통 지시문 저장·받기·허락 주기·다시 승인·「키 넣기」가 여러 에이전트에 한꺼번에 몰려도 서로 물리지 않는다.
#[tokio::test]
async fn saves_grants_and_keys_never_deadlock() {
    use harkroom_server::core::{exec_key_central as kc, exec_key_enter as ke};
    let Some(w) = World::new(true).await else {
        return;
    };
    let mut bots = vec![];
    let mut grants = vec![];
    for i in 0..4 {
        let bot = w.receiver(&format!("gk-q-{i}")).await;
        grants.push(w.grant(&w.alice, &bot).await);
        bots.push(bot);
    }
    let me = harkroom_server::auth::Account {
        id: w.alice.clone(),
        handle: "gk-alice".into(),
        display_name: "gk-alice".into(),
        kind: "human".into(),
        is_admin: true,
        role: "owner".into(),
        status: "active".into(),
        status_text: None,
        avatar_attachment_id: None,
    };
    let auth = harkroom_server::auth::Auth {
        via: Some(harkroom_server::auth::Via::Session),
        ..Default::default()
    };
    let ok = |s: u16, v: &Value| assert!(matches!(s, 200 | 409), "{s} {v}");
    for round in 0..12 {
        let base = w.publish(&bots[0]).await;
        let [(save, body), (recv, off)] = w.shared_edits(&bots[1], base).await;
        let patches = async {
            for (i, bot) in bots.iter().enumerate().rev() {
                let body = json!({ "instructions": format!("Text {round} {i}."),
                    "sharedInstructions": true, "sharedInstructionsRevision": base });
                let (s, v) = w.patch(bot, ALICE, &body).await;
                ok(s, &v);
            }
        };
        let gives = async {
            for ((secret, grant), bot) in grants.iter().zip(&bots) {
                let path = format!("/secrets/{secret}/grants");
                let body = json!({ "agentId": bot, "operator": "any" });
                let (s, v) = w.call(Method::PUT, &path, ALICE, &body).await;
                ok(s, &v);
                let ids = (secret.clone(), grant.clone());
                let (s, v) = w.reapprove(&ids, ALICE, None).await;
                ok(s, &v);
            }
        };
        let keys = async {
            let secret = one(&w.pool, ke::NEW_ID_SQL, &[]).await;
            let mut body = json!({ "provider": "anthropic", "value": "k", "agentIds": bots });
            let (input, agents) = kc::parse(&mut body, &me, &auth).unwrap();
            let s = ke::Sealed {
                secret_id: &secret,
                sealed: "m",
                size_bytes: 1,
                env: None,
            };
            if round < 6 {
                kc::enter(&w.pool, &me, &auth, &input, &agents, s)
                    .await
                    .unwrap();
            }
        };
        let saves = async {
            let (a, b) = tokio::join!(
                w.call(Method::PUT, save, BOSS, &body),
                w.call(Method::PUT, recv, BOSS, &off)
            );
            ok(a.0, &a.1);
            ok(b.0, &b.1);
        };
        tokio::join!(patches, gives, keys, saves);
    }
}
