//! 구독 사용량(표 `provider_usage`, 마이그 340·341·343)을 실제 Postgres 와 라우터로 — 본인만 읽고 끄는지, 남의 풀에 쓰이지 않는지, 지우는 길이 모두
//! 도는지. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다). 이름·메일은 모두 지어낸 것이다.
mod common;

use axum::http::{Method, StatusCode};
use futures_util::{SinkExt, StreamExt};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::account_delete::{Outcome, delete_human_account};
use harkroom_server::core::events::Hub;
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::OperatorHub;
use harkroom_server::core::provider_usage::{KEEP_MS, Report, parse, store};
use harkroom_server::loops::provider_usage::prune;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const KEY: [u8; 32] = [7; 32];
const LABEL: &str = "Org-Lime";

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

struct World {
    admin: PgPool,
    write: PgPool,
    core: Arc<OperatorCore>,
    base: String,
}

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let admin = PgPool::connect(&url).await.unwrap();
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => sqlx::postgres::PgPoolOptions::new()
            .max_connections(6)
            .connect(&w)
            .await
            .unwrap(),
        Err(_) => admin.clone(),
    };
    let core = OperatorCore::new(
        admin.clone(),
        write.clone(),
        Arc::new(harkroom_server::trust_proxy::parse(None).unwrap()),
        Hub::new(),
        OperatorHub::new(),
        OpTiming::default(),
    );
    core.usage_key.set(KEY).unwrap();
    let app = router(
        core.clone(),
        AuthPools {
            read: admin.clone(),
            write: Some(write.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let base = format!("http://{}", common::serve(app).await);
    Some(World {
        admin,
        write,
        core,
        base,
    })
}

impl World {
    async fn account(&self, handle: &str, kind: &str, role: &str) -> String {
        sqlx::query_scalar(
            "insert into account(handle, display_name, kind, login_id, role, is_admin) \
             values ($1, $1, $2, case when $2 = 'human' then $1 end, $3, $3 <> 'member') returning id::text",
        )
        .bind(handle)
        .bind(kind)
        .bind(role)
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }
    /// 세션 토큰은 `s-<handle>`. 올리기 전 안내를 이미 확인한 사람이다.
    async fn human(&self, handle: &str, role: &str) -> String {
        let id = self.newcomer(handle, role).await;
        sqlx::query("insert into provider_usage_notice(account_id) values ($1::uuid)")
            .bind(&id)
            .execute(&self.admin)
            .await
            .unwrap();
        id
    }
    /// 안내를 아직 확인하지 않은 사람.
    async fn newcomer(&self, handle: &str, role: &str) -> String {
        let id = self.account(handle, "human", role).await;
        sqlx::query("insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')")
            .bind(hash_token(&format!("s-{handle}")))
            .bind(&id)
            .execute(&self.admin)
            .await
            .unwrap();
        id
    }
    /// 기기 토큰은 `hkop_<name>`.
    async fn device(&self, owner: &str, name: &str) -> String {
        sqlx::query_scalar(
            "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $3) returning id::text",
        )
        .bind(owner)
        .bind(name)
        .bind(hash_token(&format!("hkop_{name}")))
        .fetch_one(&self.admin)
        .await
        .unwrap()
    }
    /// 그 기기에 그 이름의 풀이 있다고 적는다.
    async fn pool_on(&self, device: &str, name: &str) {
        harkroom_server::core::operator_pools::record(
            &self.admin,
            device,
            &[("claude-code".to_owned(), name.to_owned())],
            64,
        )
        .await
        .unwrap();
    }
    async fn send(&self, device: &str, pool: &str, accounts: Value) -> bool {
        self.send_at(device, pool, accounts, now_ms()).await
    }
    async fn send_at(&self, device: &str, pool: &str, accounts: Value, now: i64) -> bool {
        let f = report(pool, accounts);
        let r = parse(f.as_object().unwrap(), now).unwrap();
        store(&self.write, device, &r, Some(&KEY), now)
            .await
            .unwrap()
    }
    async fn rows(&self, device: &str) -> i64 {
        sqlx::query_scalar("select count(*) from provider_usage where operator_id = $1::uuid")
            .bind(device)
            .fetch_one(&self.admin)
            .await
            .unwrap()
    }
    async fn call(
        &self,
        m: Method,
        path: &str,
        token: &str,
        more: &[(&str, &str)],
        body: &str,
    ) -> (StatusCode, Value, String) {
        let auth = format!("Bearer {token}");
        let mut h = vec![("authorization", auth.as_str())];
        if !body.is_empty() {
            h.push(("content-type", "application/json"));
        }
        h.extend_from_slice(more);
        let (s, heads, b) = common::send(&self.base, m, path, &h, body).await;
        let cache = heads
            .get("cache-control")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        (s, serde_json::from_str(&b).unwrap_or(Value::Null), cache)
    }
    async fn mine(&self, token: &str) -> (StatusCode, Value, String) {
        self.call(Method::GET, "/accounts/me/provider-usage", token, &[], "")
            .await
    }
}

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

const NOTICE: &str = "/accounts/me/provider-usage/notice";
const YES: &str = r#"{"confirmed":true}"#;

impl World {
    /// 일꾼이 권한을 보고 줄을 열 때까지 기다린다.
    async fn opened(&self) {
        for _ in 0..100 {
            if self.core.hub.usage_lane().is_open() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the usage worker did not start");
    }
    /// 사용량을 올릴 줄 아는 기기로 붙는다.
    async fn socket(&self, device_name: &str) -> Ws {
        self.socket_as(device_name, json!({"type": "hello", "usageReport": true}))
            .await
    }
    /// 새로고침까지 아는 기기로 붙는다.
    async fn fresh_socket(&self, device_name: &str) -> Ws {
        self.socket_as(
            device_name,
            json!({"type": "hello", "usageReport": true, "usageRefresh": true}),
        )
        .await
    }
    async fn socket_as(&self, device_name: &str, hello: Value) -> Ws {
        let mut req = format!("{}/operator", self.base.replace("http://", "ws://"))
            .into_client_request()
            .unwrap();
        req.headers_mut().insert(
            "authorization",
            format!("Bearer hkop_{device_name}").parse().unwrap(),
        );
        let mut ws = tokio_tungstenite::connect_async(req).await.unwrap().0;
        ws.send(Message::Text(hello.to_string().into()))
            .await
            .unwrap();
        ws
    }
}

/// 다음 `usage.upload` 의 값. `wait` 안에 없으면 None.
async fn told(ws: &mut Ws, wait: Duration) -> Option<bool> {
    tokio::time::timeout(wait, async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Text(t) = m {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["type"] == "usage.upload" {
                    return v["enabled"].as_bool();
                }
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

fn report(pool: &str, accounts: Value) -> Value {
    json!({"type": "usage.report", "enabled": true,
        "pools": [{"harness": "claude-code", "pool": pool, "complete": true, "accounts": accounts}]})
}

fn acct(name: &str, read_at: i64) -> Value {
    json!({"account": name, "label": LABEL, "sameAs": "0123456789abcdef", "readAtMs": read_at,
        "session": {"usedPercent": 22, "resetsAtMs": null}, "weekly": {"usedPercent": 75, "resetsAtMs": read_at + 1000}})
}

#[tokio::test]
async fn only_the_owner_reads_and_switches() {
    let Some(w) = world().await else { return };
    let me = w.human("pu-me", "member").await;
    w.human("pu-other", "member").await;
    w.human("pu-admin", "admin").await;
    let bot = w.account("pu-bot", "agent", "member").await;
    sqlx::query(
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
    )
    .bind(&bot)
    .bind(&me)
    .execute(&w.admin)
    .await
    .unwrap();
    sqlx::query("insert into pat(account_id, label, token_hash) values ($1::uuid, 't', $2)")
        .bind(&bot)
        .bind(hash_token("pat-bot"))
        .execute(&w.admin)
        .await
        .unwrap();
    let (d1, d2) = (w.device(&me, "pu-d1").await, w.device(&me, "pu-d2").await);
    sqlx::query("insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)")
        .bind(&bot)
        .bind(&d1)
        .bind(&me)
        .execute(&w.admin)
        .await
        .unwrap();
    for d in [&d1, &d2] {
        w.pool_on(d, "team").await;
        assert!(w.send(d, "team", json!([acct("a1", now_ms())])).await);
    }

    let (s, v, cache) = w.mine("s-pu-me").await;
    assert_eq!((s, cache.as_str()), (StatusCode::OK, "no-store"));
    let devices = v["devices"].as_array().unwrap();
    assert_eq!(devices.len(), 2);
    let a = &devices[0]["pools"][0]["accounts"][0];
    assert_eq!(a["label"], LABEL);
    assert_eq!(
        a["limits"]["session"],
        json!({"usedPercent": 22.0, "resetsAt": null})
    );
    assert_eq!(a["limits"]["weekly"]["usedPercent"], 75.0);
    // 두 기기의 같은 구독은 같은 번호다. 비교용 값은 어느 꼴로도 나가지 않는다.
    assert_eq!(a["sameGroup"], 1);
    assert_eq!(devices[1]["pools"][0]["accounts"][0]["sameGroup"], 1);
    let saved: String = sqlx::query_scalar("select min(same_key) from provider_usage")
        .fetch_one(&w.admin)
        .await
        .unwrap();
    assert!(!saved.contains("0123456789abcdef"));
    assert!(!v.to_string().contains(&saved) && !v.to_string().contains("0123456789abcdef"));

    // 다른 사람·관리자는 제 것만(없음) 본다.
    for t in ["s-pu-other", "s-pu-admin"] {
        let (s, v, _) = w.mine(t).await;
        assert_eq!((s, &v["devices"]), (StatusCode::OK, &json!([])), "{t}");
    }
    // 관리자가 남의 기기까지 보는 목록에도 사용량은 끼지 않는다.
    let (_, ops, _) = w
        .call(Method::GET, "/operators", "s-pu-admin", &[], "")
        .await;
    assert_eq!(ops["operators"].as_array().unwrap().len(), 2);
    assert!(!ops.to_string().contains(LABEL) && !ops.to_string().contains("usage"));

    let path = format!("/operators/{d1}/usage-upload");
    let off = r#"{"enabled":false}"#;
    // 에이전트 토큰, 기기 토큰, 기기 토큰으로 선 에이전트 — 읽지도 바꾸지도 못한다.
    let as_bot = [("x-harkroom-agent", bot.as_str())];
    for (t, more) in [
        ("pat-bot", &[][..]),
        ("hkop_pu-d1", &[][..]),
        ("hkop_pu-d1", &as_bot[..]),
    ] {
        let (s, v, _) = w
            .call(Method::GET, "/accounts/me/provider-usage", t, more, "")
            .await;
        assert_eq!(
            (s, &v["error"]["code"]),
            (StatusCode::FORBIDDEN, &json!("forbidden")),
            "{t}"
        );
        let (s, _, _) = w.call(Method::PUT, &path, t, more, off).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{t}");
    }
    assert_eq!(w.mine("nobody").await.0, StatusCode::UNAUTHORIZED);
    // 다른 사람과 관리자에게는 없는 기기다.
    for t in ["s-pu-other", "s-pu-admin"] {
        assert_eq!(
            w.call(Method::PUT, &path, t, &[], off).await.0,
            StatusCode::NOT_FOUND,
            "{t}"
        );
    }
    assert_eq!(
        (w.rows(&d1).await, w.rows(&d2).await),
        (1, 1),
        "아무도 끄지 못했다"
    );
    assert_eq!(
        w.call(Method::PUT, &path, "s-pu-me", &[], "{}").await.0,
        StatusCode::BAD_REQUEST
    );

    sqlx::query("update credential_presence set capacity = 3 where operator_id = $1::uuid")
        .bind(&d1)
        .execute(&w.admin)
        .await
        .unwrap();
    // 주인이 끈다(기기는 끊겨 있다) — 곧바로 지워지고, 그 뒤의 보고는 받지 않는다. 다른 기기는 그대로다.
    let (s, v, _) = w.call(Method::PUT, &path, "s-pu-me", &[], off).await;
    assert_eq!((s, &v["upload"]), (StatusCode::OK, &json!(false)));
    assert!(!w.send(&d1, "team", json!([acct("a1", now_ms())])).await);
    assert_eq!((w.rows(&d1).await, w.rows(&d2).await), (0, 1));
    let (_, v, _) = w.mine("s-pu-me").await;
    let d = v["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["operatorId"] == json!(d1))
        .unwrap();
    assert_eq!(d["upload"], false);
    assert_eq!(
        (&d["pools"][0]["pool"], &d["pools"][0]["accounts"]),
        (&json!("team"), &json!([])),
        "연결 이름은 남는다"
    );
    assert_eq!(d["pools"][0]["accountCount"], 3, "계정 수도 남는다");
    // 다시 켜면 받는다.
    w.call(Method::PUT, &path, "s-pu-me", &[], r#"{"enabled":true}"#)
        .await;
    assert!(w.send(&d1, "team", json!([acct("a1", now_ms())])).await);

    // 알림은 주인에게만 가고 기기 id 뿐이다. 감사에도 이름이 없다.
    let events: Vec<String> = sqlx::query_scalar(
        "select event::text from event_outbox where event->>'type' = 'usage.changed'",
    )
    .fetch_all(&w.admin)
    .await
    .unwrap();
    assert!(!events.is_empty());
    for e in &events {
        let e: Value = serde_json::from_str(e).unwrap();
        assert_eq!(e["audience"], json!([me]));
        assert!(
            e.as_object().unwrap().keys().all(|k| [
                "type",
                "operatorId",
                "audience",
                "uploadSwitched"
            ]
            .contains(&k.as_str())),
            "{e}"
        );
    }
    let leaked: i64 = sqlx::query_scalar(
        "select count(*) from audit_log where detail::text like '%' || $1 || '%'",
    )
    .bind(LABEL)
    .fetch_one(&w.admin)
    .await
    .unwrap();
    assert_eq!(leaked, 0);
}

/// 표의 모든 칸을 글로 — bytea 는 바이트 그대로 훑는다.
async fn whole_table(w: &World) -> String {
    let rows: Vec<(String, Option<Vec<u8>>)> =
        sqlx::query_as("select to_jsonb(u)::text, label_sealed from provider_usage u")
            .fetch_all(&w.admin)
            .await
            .unwrap();
    rows.iter()
        .map(|(t, b)| {
            format!(
                "{t} {}",
                String::from_utf8_lossy(b.as_deref().unwrap_or(&[]))
            )
        })
        .collect()
}

/// 본인 화면에 보이는 이름들(기기 → 풀 → 계정 차례).
fn names(v: &Value) -> Vec<Value> {
    v["devices"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|d| d["pools"].as_array().unwrap())
        .flat_map(|p| p["accounts"].as_array().unwrap())
        .map(|a| a["label"].clone())
        .collect()
}

async fn changes(w: &World) -> i64 {
    sqlx::query_scalar("select count(*) from event_outbox where event->>'type' = 'usage.changed'")
        .fetch_one(&w.admin)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_table_never_holds_a_plain_name() {
    let Some(w) = world().await else { return };
    let me = w.human("pn-me", "member").await;
    let d = w.device(&me, "pn-d").await;
    w.pool_on(&d, "team").await;
    assert!(w.send(&d, "team", json!([acct("a1", now_ms())])).await);
    let raw = whole_table(&w).await;
    let hex = hex::encode(LABEL);
    assert!(raw.contains("label_sealed") && !raw.contains(LABEL) && !raw.contains(&hex));
    assert_eq!(names(&w.mine("s-pn-me").await.1), [json!(LABEL)]);
    // 평문을 받는 칸이 남아 있지 않다.
    let plain: i64 = sqlx::query_scalar(
        "select count(*) from information_schema.columns where table_name = 'provider_usage' and column_name = 'label'",
    )
    .fetch_one(&w.admin)
    .await
    .unwrap();
    assert_eq!(plain, 0);
}

#[tokio::test]
async fn without_the_server_key_the_name_is_empty() {
    let Some(w) = world().await else { return };
    let me = w.human("px-me", "member").await;
    let d = w.device(&me, "px-d").await;
    w.pool_on(&d, "team").await;
    let now = now_ms();
    let f = report("team", json!([acct("a1", now)]));
    let r = parse(f.as_object().unwrap(), now).unwrap();
    assert!(store(&w.write, &d, &r, None, now).await.unwrap());
    assert!(!whole_table(&w).await.contains(LABEL));
    let blank: bool = sqlx::query_scalar("select label_sealed is null from provider_usage")
        .fetch_one(&w.admin)
        .await
        .unwrap();
    assert!(blank);
    let (_, v, _) = w.mine("s-px-me").await;
    assert_eq!(names(&v), [Value::Null]);
    assert_eq!(
        v["devices"][0]["pools"][0]["accounts"][0]["limits"]["weekly"]["usedPercent"], 75.0,
        "이름만 비고 사용률은 남는다"
    );
    // 키가 없는 동안의 되풀이도 「바뀜」이 아니다. 키가 생기면 다음 보고에서 이름이 찬다.
    assert!(!store(&w.write, &d, &r, None, now).await.unwrap());
    assert!(store(&w.write, &d, &r, Some(&KEY), now).await.unwrap());
    assert_eq!(names(&w.mine("s-px-me").await.1), [json!(LABEL)]);
    // 다른 키로 봉한 이름은 오류가 아니라 빈 이름이다.
    assert!(store(&w.write, &d, &r, Some(&[9; 32]), now).await.unwrap());
    let (s, v, _) = w.mine("s-px-me").await;
    assert_eq!((s, names(&v)), (StatusCode::OK, vec![Value::Null]));
}

#[tokio::test]
async fn the_same_report_twice_tells_once() {
    let Some(w) = world().await else { return };
    let me = w.human("pt-me", "member").await;
    let d = w.device(&me, "pt-d").await;
    w.pool_on(&d, "team").await;
    let sealed = async || -> Vec<u8> {
        sqlx::query_scalar("select label_sealed from provider_usage")
            .fetch_one(&w.admin)
            .await
            .unwrap()
    };
    let mut a = acct("a1", now_ms());
    assert!(w.send(&d, "team", json!([a])).await);
    let first = sealed().await;
    assert!(!w.send(&d, "team", json!([a])).await);
    assert_ne!(first, sealed().await, "암호문은 달라졌다");
    assert_eq!(changes(&w).await, 1);
    // 이름이 정말 바뀌면 알린다.
    a["label"] = json!("Org-Mint");
    assert!(w.send(&d, "team", json!([a])).await);
    assert_eq!(changes(&w).await, 2);
}

#[tokio::test]
async fn a_name_moved_to_another_row_does_not_open() {
    let Some(w) = world().await else { return };
    let me = w.human("pv-me", "member").await;
    let (d1, d2) = (w.device(&me, "pv-d1").await, w.device(&me, "pv-d2").await);
    for (d, p) in [(&d1, "team"), (&d1, "other"), (&d2, "team")] {
        w.pool_on(d, p).await;
    }
    // 차례: (d1, other, a1) · (d1, team, a1) · (d1, team, a2) · (d2, team, a1)
    w.send(&d1, "other", json!([acct("a1", now_ms())])).await;
    w.send(
        &d1,
        "team",
        json!([acct("a1", now_ms()), acct("a2", now_ms())]),
    )
    .await;
    w.send(&d2, "team", json!([acct("a1", now_ms())])).await;
    assert_eq!(names(&w.mine("s-pv-me").await.1), vec![json!(LABEL); 4]);
    // (d1, team, a1) 의 암호문을 나머지 셋에 옮긴다 — 풀만·계정 자리만·기기만 다른 줄이다.
    let moved = sqlx::query(
        "update provider_usage u set label_sealed = s.label_sealed \
           from provider_usage s join exec_credential c on c.id = s.credential_id and c.pool_name = 'team' \
          where s.operator_id = $1::uuid and s.account_ref = 'a1' \
            and (u.credential_id, u.operator_id, u.account_ref) <> (s.credential_id, s.operator_id, s.account_ref)",
    )
    .bind(&d1)
    .execute(&w.admin)
    .await
    .unwrap();
    assert_eq!(moved.rows_affected(), 3);
    let (s, v, _) = w.mine("s-pv-me").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(
        names(&v),
        [Value::Null, json!(LABEL), Value::Null, Value::Null]
    );
}

#[tokio::test]
async fn a_device_writes_only_its_owners_pools_that_it_has() {
    let Some(w) = world().await else { return };
    let (a, b) = (
        w.human("pw-a", "member").await,
        w.human("pw-b", "member").await,
    );
    let (da, da2, db) = (
        w.device(&a, "pw-da").await,
        w.device(&a, "pw-da2").await,
        w.device(&b, "pw-db").await,
    );
    w.pool_on(&da, "team").await;
    w.pool_on(&da2, "other").await;
    w.send(&da, "team", json!([acct("a1", now_ms())])).await;
    // 남의 풀 이름, 본인 풀이지만 그 기기에 없는 풀 — 저장되지 않는다. 본문에 적은 기기·주인 id 는 읽지 않는다.
    let mut f = report("team", json!([acct("evil", now_ms())]));
    f["operatorId"] = json!(da);
    f["ownerAccountId"] = json!(a);
    let r = parse(f.as_object().unwrap(), now_ms()).unwrap();
    assert!(
        !store(&w.write, &db, &r, Some(&KEY), now_ms())
            .await
            .unwrap()
    );
    assert!(!w.send(&da, "other", json!([acct("a1", now_ms())])).await);
    let all: Vec<(String, String)> =
        sqlx::query_as("select operator_id::text, account_ref from provider_usage")
            .fetch_all(&w.admin)
            .await
            .unwrap();
    assert_eq!(all, vec![(da.clone(), "a1".to_owned())]);

    // 두 사람이 같은 구독을 써도 저장한 비교용 값은 다르다. 서버 키가 없으면 비운다.
    w.pool_on(&db, "team").await;
    w.send(&db, "team", json!([acct("b1", now_ms())])).await;
    let kinds: i64 = sqlx::query_scalar("select count(distinct same_key) from provider_usage")
        .fetch_one(&w.admin)
        .await
        .unwrap();
    assert_eq!(kinds, 2);
    let f = report("team", json!([acct("b2", now_ms())]));
    let r = parse(f.as_object().unwrap(), now_ms()).unwrap();
    store(&w.write, &db, &r, None, now_ms()).await.unwrap();
    let empty: bool = sqlx::query_scalar(
        "select same_key is null from provider_usage where operator_id = $1::uuid and account_ref = 'b2'",
    )
    .bind(&db)
    .fetch_one(&w.admin)
    .await
    .unwrap();
    assert!(empty);

    // 끝까지 읽은 목록에 없는 계정만 지운다.
    w.send(
        &da,
        "team",
        json!([acct("a1", now_ms()), acct("a2", now_ms())]),
    )
    .await;
    let mut part = report("team", json!([acct("a1", now_ms())]));
    part["pools"][0]["complete"] = json!(false);
    let r = parse(part.as_object().unwrap(), now_ms()).unwrap();
    store(&w.write, &da, &r, Some(&KEY), now_ms())
        .await
        .unwrap();
    assert_eq!(w.rows(&da).await, 2);
    w.send(&da, "team", json!([acct("a1", now_ms())])).await;
    assert_eq!(w.rows(&da).await, 1);

    // 그 기기에서 풀이 빠지면 같이 지워진다.
    sqlx::query("delete from credential_presence where operator_id = $1::uuid")
        .bind(&da)
        .execute(&w.admin)
        .await
        .unwrap();
    assert_eq!(w.rows(&da).await, 0);
    // 기기가 「껐다」고 알리면 모두 지운다.
    assert!(
        store(&w.write, &db, &Report::Off, Some(&KEY), now_ms())
            .await
            .unwrap()
    );
    assert_eq!(w.rows(&db).await, 0);
}

#[tokio::test]
async fn a_pool_on_a_device_keeps_at_most_32_accounts() {
    let Some(w) = world().await else { return };
    let me = w.human("pc-me", "member").await;
    let d = w.device(&me, "pc-d").await;
    w.pool_on(&d, "team").await;
    let batch = |from: usize, n: usize, complete: bool| {
        let list: Vec<Value> = (from..from + n)
            .map(|i| acct(&format!("a{i}"), now_ms()))
            .collect();
        let mut f = report("team", json!(list));
        f["pools"][0]["complete"] = json!(complete);
        parse(f.as_object().unwrap(), now_ms()).unwrap()
    };
    let put = async |r: Report| store(&w.write, &d, &r, Some(&KEY), now_ms()).await.unwrap();
    for i in 0..4 {
        put(batch(i * 20, 20, false)).await;
        assert!(w.rows(&d).await <= 32);
    }
    assert_eq!(w.rows(&d).await, 32);
    assert!(!put(batch(200, 1, false)).await, "새 계정은 받지 않는다");
    // 꽉 차도 있던 계정의 갱신은 받는다.
    let mut a = acct("a0", now_ms());
    a["session"]["usedPercent"] = json!(61);
    let mut f = report("team", json!([a]));
    f["pools"][0]["complete"] = json!(false);
    assert!(put(parse(f.as_object().unwrap(), now_ms()).unwrap()).await);
    let pct: f64 = sqlx::query_scalar(
        "select (limits->'session'->>'usedPercent')::float8 from provider_usage where account_ref = 'a0'",
    )
    .fetch_one(&w.admin)
    .await
    .unwrap();
    assert_eq!(pct, 61.0);
    // 끝까지 읽은 목록이면 빠진 계정의 자리에 새 계정이 모두 들어간다.
    put(batch(100, 32, true)).await;
    let (n, new): (i64, i64) = sqlx::query_as(
        "select count(*), count(*) filter (where substr(account_ref, 2)::int between 100 and 131) from provider_usage",
    )
    .fetch_one(&w.admin)
    .await
    .unwrap();
    assert_eq!((n, new), (32, 32));
    // 동시에 와도 넘지 않는다.
    put(batch(100, 20, true)).await;
    let more: Vec<Report> = (0..4).map(|i| batch(300 + i * 12, 12, false)).collect();
    let now = now_ms();
    let all = futures_util::future::join_all(
        more.iter().map(|r| store(&w.write, &d, r, Some(&KEY), now)),
    )
    .await;
    assert!(all.iter().all(Result::is_ok));
    assert_eq!(w.rows(&d).await, 32);
}

#[tokio::test]
async fn replacing_a_device_keeps_its_upload_switch() {
    let Some(w) = world().await else { return };
    let me = w.human("pr-me", "member").await;
    let (off, on) = (w.device(&me, "pr-off").await, w.device(&me, "pr-on").await);
    let (s, _, _) = w
        .call(
            Method::PUT,
            &format!("/operators/{off}/usage-upload"),
            "s-pr-me",
            &[],
            r#"{"enabled":false}"#,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    for (old, want) in [(&off, false), (&on, true)] {
        let (_, c, _) = w
            .call(
                Method::POST,
                "/operators/register-codes",
                "s-pr-me",
                &[],
                "{}",
            )
            .await;
        let body = json!({"code": c["code"], "name": "pr-new", "replaces": old}).to_string();
        let (s, v, _) = w
            .call(Method::POST, "/operators/claim", "", &[], &body)
            .await;
        assert_eq!(
            (s, &v["replaced"]["operatorId"]),
            (StatusCode::OK, &json!(old))
        );
        let new = v["operator"]["id"].as_str().unwrap();
        let upload: bool =
            sqlx::query_scalar("select usage_upload from operator where id = $1::uuid")
                .bind(new)
                .fetch_one(&w.admin)
                .await
                .unwrap();
        assert_eq!(upload, want);
        w.pool_on(new, "team").await;
        assert_eq!(
            w.send(new, "team", json!([acct("a1", now_ms())])).await,
            want,
            "꺼진 채면 올라온 값을 받지 않는다"
        );
    }
}

#[tokio::test]
async fn every_way_a_device_ends_removes_its_rows() {
    let Some(w) = world().await else { return };
    let me = w.human("pe-me", "member").await;
    let mut ds = vec![];
    for n in ["pe-del", "pe-old", "pe-acct", "pe-keep"] {
        let owner = if n == "pe-keep" {
            w.human("pe-other", "member").await
        } else {
            me.clone()
        };
        let d = w.device(&owner, n).await;
        w.pool_on(&d, "team").await;
        w.send(&d, "team", json!([acct("a1", now_ms())])).await;
        assert_eq!(w.rows(&d).await, 1);
        ds.push(d);
    }
    // 1) 기기 삭제
    let (s, _, _) = w
        .call(
            Method::DELETE,
            &format!("/operators/{}", ds[0]),
            "s-pe-me",
            &[],
            "",
        )
        .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(w.rows(&ds[0]).await, 0);
    assert!(
        !w.send(&ds[0], "team", json!([acct("a1", now_ms())])).await,
        "폐기된 기기는 다시 쓰지 못한다"
    );
    // 2) 다시 등록하며 교체
    let (_, c, _) = w
        .call(
            Method::POST,
            "/operators/register-codes",
            "s-pe-me",
            &[],
            "{}",
        )
        .await;
    let body = json!({"code": c["code"], "name": "pe-new", "replaces": ds[1]}).to_string();
    let (s, v, _) = w
        .call(Method::POST, "/operators/claim", "", &[], &body)
        .await;
    assert_eq!(
        (s, &v["replaced"]["operatorId"]),
        (StatusCode::OK, &json!(ds[1]))
    );
    assert_eq!(w.rows(&ds[1]).await, 0);
    // 3) 계정 삭제
    assert_eq!(w.rows(&ds[2]).await, 1);
    // 이 시험 역할에는 계정 삭제의 권한이 없어 관리 연결로 부른다.
    assert!(matches!(
        delete_human_account(&w.admin, &me).await.unwrap(),
        Outcome::Deleted { .. }
    ));
    assert_eq!(w.rows(&ds[2]).await, 0);
    assert_eq!(w.rows(&ds[3]).await, 1, "남의 기기는 그대로다");
}

#[tokio::test]
async fn an_old_reading_ends_seven_days_after_it_was_read() {
    let Some(w) = world().await else { return };
    let me = w.human("pk-me", "member").await;
    let d = w.device(&me, "pk-d").await;
    w.pool_on(&d, "team").await;
    let (now, min) = (now_ms(), 60_000);
    let accounts = json!([
        acct("old", now - KEEP_MS + min),
        {"account": "never", "label": LABEL, "error": "timeout"},
        acct("future", now + KEEP_MS),
    ]);
    assert!(w.send_at(&d, "team", accounts.clone(), now).await);
    assert_eq!(w.rows(&d).await, 3);
    // 같은 값을 계속 올려도 읽은 때부터 센다.
    w.send_at(&d, "team", accounts.clone(), now + 2 * min).await;
    let left: Vec<String> = sqlx::query_scalar("select account_ref from provider_usage order by 1")
        .fetch_all(&w.admin)
        .await
        .unwrap();
    assert_eq!(left, ["future", "never"]);

    // 올라오지 않아도 정리가 지운다. 지우는 일이 늦어도 읽기에는 나오지 않는다.
    sqlx::query("update provider_usage set read_at = read_at - interval '8 days', first_seen_at = first_seen_at - interval '8 days'")
        .execute(&w.admin)
        .await
        .unwrap();
    let (_, v, _) = w.mine("s-pk-me").await;
    assert_eq!(v["devices"][0]["pools"][0]["accounts"], json!([]));
    assert_eq!(prune(&w.write).await.unwrap(), 2);
    // 한 번도 못 읽은 계정은 이름이 비고, 다시 올려도 이름이 돌아오지 않는다.
    w.send(&d, "team", json!([{"account": "never", "label": LABEL}]))
        .await;
    let rows: Vec<(String, Option<Vec<u8>>)> =
        sqlx::query_as("select account_ref, label_sealed from provider_usage")
            .fetch_all(&w.admin)
            .await
            .unwrap();
    assert_eq!(rows, vec![("never".to_owned(), None)]);
}

#[tokio::test]
async fn the_socket_takes_reports_and_tells_the_switch() {
    let Some(w) = world().await else { return };
    let me = w.human("ps-me", "member").await;
    let d = w.device(&me, "ps-d").await;
    w.pool_on(&d, "team").await;
    let mut shared = w.core.hub.subscribe_frames();
    let mut req = format!("{}/operator", w.base.replace("http://", "ws://"))
        .into_client_request()
        .unwrap();
    req.headers_mut()
        .insert("authorization", "Bearer hkop_ps-d".parse().unwrap());
    let mut ws = tokio_tungstenite::connect_async(req).await.unwrap().0;
    // 일꾼이 권한을 보고 줄을 열 때까지 잠깐 둔다.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut say = async |v: Value| ws.send(Message::Text(v.to_string().into())).await.unwrap();
    say(json!({"type": "hello", "usageReport": true})).await;
    let mut big = report("team", json!([acct("big", now_ms())]));
    big["pad"] = json!("x".repeat(70_000));
    say(big).await;
    say(report("team", json!([acct("a1", now_ms())]))).await;
    let mut got = 0;
    for _ in 0..50 {
        got = w.rows(&d).await;
        if got > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(got, 1);
    let who: String = sqlx::query_scalar("select account_ref from provider_usage")
        .fetch_one(&w.admin)
        .await
        .unwrap();
    assert_eq!(who, "a1", "너무 큰 프레임은 버린다");
    // 공용 줄에는 hello 만 지나갔다.
    while let Ok((_, f)) = shared.try_recv() {
        assert_ne!(f["type"], "usage.report");
    }
    let (_, v, _) = w.mine("s-ps-me").await;
    assert_eq!(
        (&v["devices"][0]["online"], &v["devices"][0]["canReport"]),
        (&json!(true), &json!(true))
    );

    let (s, _, _) = w
        .call(
            Method::PUT,
            &format!("/operators/{d}/usage-upload"),
            "s-ps-me",
            &[],
            r#"{"enabled":false}"#,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let seen = tokio::time::timeout(Duration::from_secs(10), async {
        let mut seen = vec![];
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Text(t) = m {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["type"] == "usage.upload" {
                    seen.push(v["enabled"].as_bool().unwrap());
                    if seen.last() == Some(&false) {
                        break;
                    }
                }
            }
        }
        seen
    })
    .await
    .unwrap();
    assert_eq!(seen, [true, false], "붙을 때의 값, 그다음 끈 값");
}

#[tokio::test]
async fn nothing_is_kept_until_the_owner_confirms_the_notice() {
    let Some(w) = world().await else { return };
    let me = w.newcomer("nk-me", "member").await;
    let (on, off) = (w.device(&me, "nk-on").await, w.device(&me, "nk-off").await);
    for d in [&on, &off] {
        w.pool_on(d, "team").await;
    }
    w.opened().await;
    let (mut a, mut b) = (w.socket("nk-on").await, w.socket("nk-off").await);
    let long = Duration::from_secs(10);
    assert_eq!(told(&mut a, long).await, Some(false), "켜 둔 기기도 꺼짐");
    assert_eq!(told(&mut b, long).await, Some(false));

    // 보고가 와도 0줄이다 — 저장 함수로도, 소켓으로도.
    assert!(!w.send(&on, "team", json!([acct("a1", now_ms())])).await);
    let f = report("team", json!([acct("a1", now_ms())])).to_string();
    a.send(Message::Text(f.into())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!((w.rows(&on).await, changes(&w).await), (0, 0));

    // 확인 전에도 스위치를 끄고 켤 수 있고, 켜도 기기에는 꺼짐이 간다.
    let path = |d: &str| format!("/operators/{d}/usage-upload");
    let (yes, no) = (r#"{"enabled":true}"#, r#"{"enabled":false}"#);
    w.call(Method::PUT, &path(&off), "s-nk-me", &[], no).await;
    for body in [no, yes] {
        let (s, _, _) = w.call(Method::PUT, &path(&on), "s-nk-me", &[], body).await;
        assert_eq!(s, StatusCode::OK);
    }
    while let Some(v) = told(&mut a, Duration::from_millis(700)).await {
        assert!(!v, "확인 전에는 켬이 가지 않는다");
    }
    while let Some(v) = told(&mut b, Duration::from_millis(300)).await {
        assert!(!v);
    }

    // 확인하면 켜 둔 기기만 곧바로 시작한다. 확인 전에 끈 기기는 꺼진 채다.
    let (s, v, cache) = w.call(Method::PUT, NOTICE, "s-nk-me", &[], YES).await;
    assert_eq!(
        (s, &v["needsNotice"], cache.as_str()),
        (StatusCode::OK, &json!(false), "no-store")
    );
    assert_eq!(told(&mut a, long).await, Some(true));
    while let Some(v) = told(&mut b, Duration::from_millis(700)).await {
        assert!(!v, "끈 기기에는 켬이 가지 않는다");
    }
    assert!(w.send(&on, "team", json!([acct("a1", now_ms())])).await);
    assert!(!w.send(&off, "team", json!([acct("a1", now_ms())])).await);
    assert_eq!((w.rows(&on).await, w.rows(&off).await), (1, 0));

    // 나중에 등록한 기기는 켜진 채로 시작한다.
    let late = w.device(&me, "nk-late").await;
    w.pool_on(&late, "team").await;
    let mut c = w.socket("nk-late").await;
    assert_eq!(told(&mut c, long).await, Some(true));
    assert!(w.send(&late, "team", json!([acct("a1", now_ms())])).await);
}

/// 다른 서버 프로세스가 받은 확인도 이 프로세스에 붙은 기기에 닿는다 — 이벤트만으로 알린다.
#[tokio::test]
async fn a_confirmation_from_another_process_reaches_the_devices() {
    let Some(w) = world().await else { return };
    let me = w.newcomer("np-me", "member").await;
    let other = w.newcomer("np-other", "member").await;
    w.device(&me, "np-d").await;
    w.device(&other, "np-o").await;
    w.opened().await;
    let (mut mine, mut theirs) = (w.socket("np-d").await, w.socket("np-o").await);
    let long = Duration::from_secs(10);
    assert_eq!(told(&mut mine, long).await, Some(false));
    assert_eq!(told(&mut theirs, long).await, Some(false));
    sqlx::query("insert into provider_usage_notice(account_id) values ($1::uuid)")
        .bind(&me)
        .execute(&w.admin)
        .await
        .unwrap();
    w.core
        .events
        .emit(json!({"type": "usage.changed", "noticeConfirmed": true, "audience": [me]}));
    assert_eq!(told(&mut mine, long).await, Some(true));
    assert_eq!(
        told(&mut theirs, Duration::from_millis(500)).await,
        None,
        "남의 기기는 그대로다"
    );
}

#[tokio::test]
async fn only_the_person_can_confirm_and_it_is_told_once() {
    let Some(w) = world().await else { return };
    let me = w.newcomer("nc-me", "member").await;
    let other = w.newcomer("nc-other", "member").await;
    w.newcomer("nc-admin", "owner").await;
    let bot = w.account("nc-bot", "agent", "member").await;
    let d = w.device(&me, "nc-d").await;
    for (q, a, b) in [
        (
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &bot,
            &me,
        ),
        (
            "insert into agent_assignment(agent_id, operator_id, assigned_by) select $1::uuid, id, owner_account_id from operator where owner_account_id = $2::uuid",
            &bot,
            &me,
        ),
    ] {
        sqlx::query(q)
            .bind(a)
            .bind(b)
            .execute(&w.admin)
            .await
            .unwrap();
    }
    sqlx::query("insert into pat(account_id, label, token_hash) values ($1::uuid, 't', $2)")
        .bind(&bot)
        .bind(hash_token("pat-nc"))
        .execute(&w.admin)
        .await
        .unwrap();
    w.pool_on(&d, "team").await;
    w.opened().await;
    let who = async || -> Vec<String> {
        sqlx::query_scalar("select account_id::text from provider_usage_notice")
            .fetch_all(&w.admin)
            .await
            .unwrap()
    };

    // 에이전트 토큰, 기기 토큰, 기기 토큰으로 선 에이전트는 대신 확인하지 못한다.
    let as_bot = [("x-harkroom-agent", bot.as_str())];
    for (t, more) in [
        ("pat-nc", &[][..]),
        ("hkop_nc-d", &[][..]),
        ("hkop_nc-d", &as_bot[..]),
    ] {
        let (s, _, _) = w.call(Method::PUT, NOTICE, t, more, YES).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{t}");
    }
    let (s, _, _) = w.call(Method::PUT, NOTICE, "nobody", &[], YES).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    for body in ["{}", r#"{"confirmed":false}"#, r#"{"confirmed":"true"}"#] {
        let (s, _, _) = w.call(Method::PUT, NOTICE, "s-nc-me", &[], body).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
    }
    assert!(who().await.is_empty());

    // 관리자가 본문에 남의 id 를 적어도 제 확인만 적힌다.
    let body = json!({"confirmed": true, "accountId": me}).to_string();
    w.call(Method::PUT, NOTICE, "s-nc-admin", &[], &body).await;
    assert!(!who().await.contains(&me));

    // 확인 전에도 안내에 적을 기기 이름과 스위치, 연결이 응답에 있다.
    w.call(
        Method::PUT,
        &format!("/operators/{d}/usage-upload"),
        "s-nc-me",
        &[],
        r#"{"enabled":false}"#,
    )
    .await;
    let (_, v, _) = w.mine("s-nc-me").await;
    let dev = &v["devices"][0];
    assert_eq!(v["needsNotice"], true);
    assert_eq!(
        (&dev["name"], &dev["upload"], &dev["pools"][0]["pool"]),
        (&json!("nc-d"), &json!(false), &json!("team"))
    );

    let before = changes(&w).await;
    for _ in 0..2 {
        let (s, _, _) = w.call(Method::PUT, NOTICE, "s-nc-me", &[], YES).await;
        assert_eq!(s, StatusCode::OK);
    }
    assert_eq!(changes(&w).await, before + 1, "되풀이해도 한 번만 알린다");
    let told: String = sqlx::query_scalar(
        "select event::text from event_outbox where event ? 'noticeConfirmed' and event->'audience' = jsonb_build_array($1)",
    )
    .bind(&me)
    .fetch_one(&w.admin)
    .await
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&told).unwrap(),
        json!({"type": "usage.changed", "noticeConfirmed": true, "audience": [me]}),
        "그 사람이 열어 둔 앱에만 간다"
    );
    assert_eq!(w.mine("s-nc-me").await.1["needsNotice"], false);
    assert_eq!(w.mine("s-nc-other").await.1["needsNotice"], true);
    assert!(!who().await.contains(&other));
}

/// 쓰기 권한이 하나라도 없는 서버 — 꺼졌다고 알리고(`enabled`), 「확인 전」은 알리지 않고 확인도 받지 않는다.
#[tokio::test]
async fn a_server_without_the_grant_does_not_ask() {
    let Some(w) = world().await else { return };
    w.newcomer("ng-me", "member").await;
    w.opened().await;
    let on = w.mine("s-ng-me").await.1;
    assert_eq!(
        (&on["enabled"], &on["needsNotice"]),
        (&json!(true), &json!(true))
    );
    let role: String = sqlx::query_scalar("select current_user::text")
        .fetch_one(&w.write)
        .await
        .unwrap();
    let count = || {
        sqlx::query_scalar::<_, i64>("select count(*) from provider_usage_notice")
            .fetch_one(&w.admin)
    };
    for (cut, table) in [
        ("insert", "provider_usage"),
        ("insert", "provider_usage_notice"),
    ] {
        for (verb, dir) in [("revoke", "from"), ("grant", "to")] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "{verb} {cut} on {table} {dir} \"{role}\""
            )))
            .execute(&w.admin)
            .await
            .unwrap();
            if verb == "grant" {
                continue;
            }
            // 그 권한으로 새로 뜬 서버.
            let core = OperatorCore::new(
                w.admin.clone(),
                w.write.clone(),
                Arc::new(harkroom_server::trust_proxy::parse(None).unwrap()),
                Hub::new(),
                OperatorHub::new(),
                OpTiming::default(),
            );
            let app = router(
                core.clone(),
                AuthPools {
                    read: w.admin.clone(),
                    write: Some(w.write.clone()),
                },
                Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
            );
            let bare = World {
                admin: w.admin.clone(),
                write: w.write.clone(),
                base: format!("http://{}", common::serve(app).await),
                core,
            };
            tokio::time::sleep(Duration::from_millis(500)).await;
            let (s, v, _) = bare.mine("s-ng-me").await;
            assert_eq!(
                (s, &v["enabled"], &v["needsNotice"]),
                (StatusCode::OK, &json!(false), &json!(false)),
                "{table}"
            );
            let (s, v, _) = bare.call(Method::PUT, NOTICE, "s-ng-me", &[], YES).await;
            assert_eq!(
                (s, &v["error"]["code"]),
                (StatusCode::CONFLICT, &json!("usage_off"))
            );
            assert_eq!(count().await.unwrap(), 0);
        }
    }
}

const REFRESH: &str = "/accounts/me/provider-usage/refresh";

/// 다음 `usage.refresh` 프레임 전체. `wait` 안에 없으면 None.
async fn asked(ws: &mut Ws, wait: Duration) -> Option<Value> {
    tokio::time::timeout(wait, async {
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Text(t) = m {
                let v: Value = serde_json::from_str(t.as_str()).unwrap();
                if v["type"] == "usage.refresh" {
                    return Some(v);
                }
            }
        }
        None
    })
    .await
    .ok()
    .flatten()
}

async fn answer(ws: &mut Ws, n: &Value, mut report: Value) {
    report["refreshed"] = n.clone();
    ws.send(Message::Text(report.to_string().into()))
        .await
        .unwrap();
}

impl World {
    /// 운영처럼 이벤트 표를 듣는다 — 새로고침은 이벤트로만 기기에 닿는다.
    async fn listen(&self) {
        harkroom_server::core::events::spawn_outbox_listener(
            self.admin.clone(),
            std::env::var("HARKROOM_TEST_DATABASE_URL").unwrap(),
            self.core.events.clone(),
        );
        self.opened().await;
        tokio::time::sleep(Duration::from_millis(700)).await;
    }
    /// 같은 DB 를 쓰는 다른 서버 프로세스.
    async fn sibling(&self) -> World {
        let core = OperatorCore::new(
            self.admin.clone(),
            self.write.clone(),
            Arc::new(harkroom_server::trust_proxy::parse(None).unwrap()),
            Hub::new(),
            OperatorHub::new(),
            OpTiming::default(),
        );
        let _ = core.usage_key.set(KEY);
        let app = router(
            core.clone(),
            AuthPools {
                read: self.admin.clone(),
                write: Some(self.write.clone()),
            },
            Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
        );
        World {
            admin: self.admin.clone(),
            write: self.write.clone(),
            base: format!("http://{}", common::serve(app).await),
            core,
        }
    }
    async fn refresh(&self, token: &str, body: &str) -> (StatusCode, Value) {
        let (s, v, cache) = self.call(Method::POST, REFRESH, token, &[], body).await;
        if s == StatusCode::OK {
            assert_eq!(cache, "no-store");
        }
        (s, v)
    }
    /// 그 기기의 새로고침 상태가 `want` 가 될 때까지 기다린다.
    async fn reaches(&self, token: &str, device: &str, want: &str) {
        let mut last = Value::Null;
        for _ in 0..100 {
            last = self.refresh_of(token, device).await;
            if last["state"] == want {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("{want} 가 되지 않았다: {last}");
    }
    async fn refresh_of(&self, token: &str, device: &str) -> Value {
        let (_, v, _) = self.mine(token).await;
        v["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["operatorId"] == device)
            .unwrap()["refresh"]
            .clone()
    }
}

fn state_of(v: &Value, device: &str) -> Value {
    v["devices"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["operatorId"] == device)
        .map_or(Value::Null, |d| d["state"].clone())
}

const LONG: Duration = Duration::from_secs(10);
const SHORT: Duration = Duration::from_millis(500);

/// 본인의 붙어 있는 기기에만 간다. 옛 오퍼레이터·끊긴 기기는 곧바로 그 까닭으로 끝나고, 끈 기기와 남의 기기에는 가지 않는다.
#[tokio::test]
async fn a_refresh_reaches_only_my_live_devices() {
    let Some(w) = world().await else { return };
    let me = w.human("rf-me", "member").await;
    let other = w.human("rf-other", "admin").await;
    let mut ids = vec![];
    for (owner, name) in [
        (&me, "rf-live"),
        (&me, "rf-old"),
        (&me, "rf-gone"),
        (&me, "rf-off"),
        (&other, "rf-theirs"),
    ] {
        let d = w.device(owner, name).await;
        w.pool_on(&d, "team").await;
        ids.push(d);
    }
    let [live, old, gone, off, theirs] = &ids[..] else {
        unreachable!()
    };
    w.listen().await;
    let path = format!("/operators/{off}/usage-upload");
    w.call(Method::PUT, &path, "s-rf-me", &[], r#"{"enabled":false}"#)
        .await;
    let mut a = w.fresh_socket("rf-live").await;
    let mut b = w.socket("rf-old").await;
    let mut c = w.fresh_socket("rf-off").await;
    let mut d = w.fresh_socket("rf-theirs").await;
    assert_eq!(told(&mut a, LONG).await, Some(true));
    assert_eq!(told(&mut b, LONG).await, Some(true));
    assert_eq!(told(&mut c, LONG).await, Some(false));
    assert_eq!(told(&mut d, LONG).await, Some(true));

    // 기기 토큰은 누르지 못한다. 본문이 틀리면 400.
    assert_eq!(w.refresh("hkop_rf-live", "").await.0, StatusCode::FORBIDDEN);
    assert_eq!(w.refresh("nobody", "").await.0, StatusCode::UNAUTHORIZED);
    let bad = r#"{"operatorIds":["x"]}"#;
    assert_eq!(w.refresh("s-rf-me", bad).await.0, StatusCode::BAD_REQUEST);
    // 남의 기기를 골라도 없는 것과 같다.
    let pick = json!({ "operatorIds": [theirs] }).to_string();
    let (s, v) = w.refresh("s-rf-me", &pick).await;
    assert_eq!(
        (s, &v["started"], &v["devices"]),
        (StatusCode::OK, &json!(0), &json!([]))
    );

    let (s, v) = w.refresh("s-rf-me", "").await;
    assert_eq!((s, &v["started"]), (StatusCode::OK, &json!(1)));
    assert_eq!(v["devices"].as_array().unwrap().len(), 3, "끈 기기는 없다");
    assert_eq!(state_of(&v, live), "reading");
    assert_eq!(state_of(&v, old), "unsupported");
    assert_eq!(state_of(&v, gone), "offline");
    let f = asked(&mut a, LONG).await.unwrap();
    assert_eq!(
        f,
        json!({ "type": "usage.refresh", "n": f["n"] }),
        "번호만 싣는다"
    );
    for ws in [&mut b, &mut c, &mut d] {
        assert_eq!(asked(ws, SHORT).await, None);
    }
    assert_eq!(w.refresh_of("s-rf-me", live).await["state"], "reading");
    assert_eq!(w.refresh_of("s-rf-me", off).await, Value::Null);
    assert_eq!(w.refresh_of("s-rf-other", theirs).await, Value::Null);

    // 재는 중에 또 누르면 붙는다. 묻지 않은 번호의 답은 끝으로 치지 않는다.
    assert_eq!(w.refresh("s-rf-me", "").await.1["started"], 0);
    assert_eq!(asked(&mut a, SHORT).await, None);
    let r = report("team", json!([acct("a1", now_ms())]));
    answer(&mut a, &json!(5), r.clone()).await;
    tokio::time::sleep(SHORT).await;
    assert_eq!(w.refresh_of("s-rf-me", live).await["state"], "reading");
    answer(&mut a, &f["n"], r).await;
    // 같은 기기의 보고는 10초에 하나씩 처리한다.
    tokio::time::sleep(Duration::from_secs(9)).await;
    w.reaches("s-rf-me", live, "done").await;
    assert_eq!(w.rows(live).await, 1);

    // 30초 안에는 다시 보내지 않는다.
    let (_, v) = w.refresh("s-rf-me", "").await;
    assert_eq!(
        (&v["started"], state_of(&v, live)),
        (&json!(0), json!("done"))
    );
    assert_eq!(asked(&mut a, SHORT).await, None);
}

/// 끊긴 기기를 잇달아 눌러도 이벤트는 하나만 쌓인다. 그 사이 붙으면 곧바로 간다.
#[tokio::test]
async fn pressing_for_an_offline_device_again_writes_no_new_event() {
    let Some(w) = world().await else { return };
    let me = w.human("ro-me", "member").await;
    let d = w.device(&me, "ro-d").await;
    w.pool_on(&d, "team").await;
    w.listen().await;
    let before = changes(&w).await;
    for _ in 0..3 {
        let (s, v) = w.refresh("s-ro-me", "").await;
        assert_eq!((s, &v["started"]), (StatusCode::OK, &json!(0)));
        assert_eq!(state_of(&v, &d), "offline");
    }
    assert_eq!(changes(&w).await, before + 1);
    let mut ws = w.fresh_socket("ro-d").await;
    assert_eq!(told(&mut ws, LONG).await, Some(true));
    assert_eq!(w.refresh("s-ro-me", "").await.1["started"], 1);
    assert!(asked(&mut ws, LONG).await.is_some());
}

/// 안내를 확인하기 전에는 누를 수 없고, 기기가 번호를 실어 보내도 저장되지 않는다.
#[tokio::test]
async fn a_refresh_before_the_notice_uploads_nothing() {
    let Some(w) = world().await else { return };
    let me = w.newcomer("rn-me", "member").await;
    let d = w.device(&me, "rn-d").await;
    w.pool_on(&d, "team").await;
    w.listen().await;
    let mut ws = w.fresh_socket("rn-d").await;
    assert_eq!(told(&mut ws, LONG).await, Some(false));
    let (s, v) = w.refresh("s-rn-me", "").await;
    assert_eq!(
        (s, &v["error"]["code"]),
        (StatusCode::CONFLICT, &json!("notice_required"))
    );
    // 이벤트가 꾸며져 와도 보내기 직전에 다시 확인한다.
    w.core.events.emit(json!({"type": "usage.changed", "refresh": {"n": now_ms(), "asked": [d], "offline": []}, "audience": [me]}));
    assert_eq!(asked(&mut ws, SHORT).await, None);
    let r = report("team", json!([acct("a1", now_ms())]));
    answer(&mut ws, &json!(now_ms()), r).await;
    tokio::time::sleep(SHORT).await;
    assert_eq!(w.rows(&d).await, 0);
}

/// 재는 사이 끊긴 기기와 설정 파일에서 끈 기기도 끝난다.
#[tokio::test]
async fn a_dropped_or_locally_off_device_ends_the_refresh() {
    let Some(w) = world().await else { return };
    let me = w.human("rd-me", "member").await;
    let (drop_, off) = (
        w.device(&me, "rd-drop").await,
        w.device(&me, "rd-off").await,
    );
    for d in [&drop_, &off] {
        w.pool_on(d, "team").await;
        assert!(w.send(d, "team", json!([acct("a1", now_ms())])).await);
    }
    w.listen().await;
    let (mut a, mut b) = (
        w.fresh_socket("rd-drop").await,
        w.fresh_socket("rd-off").await,
    );
    assert_eq!(told(&mut a, LONG).await, Some(true));
    assert_eq!(told(&mut b, LONG).await, Some(true));
    assert_eq!(w.refresh("s-rd-me", "").await.1["started"], 2);
    asked(&mut a, LONG).await.unwrap();
    let n = asked(&mut b, LONG).await.unwrap()["n"].clone();
    a.close(None).await.unwrap();
    w.reaches("s-rd-me", &drop_, "no_response").await;
    assert_eq!(w.rows(&drop_).await, 1, "앞 값은 남는다");
    let r = json!({"type": "usage.report", "enabled": false, "pools": []});
    answer(&mut b, &n, r).await;
    w.reaches("s-rd-me", &off, "off").await;
    assert_eq!(w.rows(&off).await, 0);
}

/// 다른 서버 프로세스에 붙은 기기에도 닿고 양쪽 상태가 같다. 받는 쪽은 주인을 다시 확인한다.
#[tokio::test]
async fn a_refresh_crosses_processes_and_the_receiver_checks_the_owner() {
    let Some(w) = world().await else { return };
    let me = w.human("rp-me", "member").await;
    let other = w.human("rp-other", "member").await;
    let d = w.device(&me, "rp-d").await;
    w.pool_on(&d, "team").await;
    let far = w.sibling().await;
    w.listen().await;
    far.listen().await;
    let mut ws = far.fresh_socket("rp-d").await;
    assert_eq!(told(&mut ws, LONG).await, Some(true));

    // 남의 이름으로 온 요청은 기기에 가지 않는다.
    far.core.events.emit(json!({"type": "usage.changed", "refresh": {"n": now_ms(), "asked": [d], "offline": []}, "audience": [other]}));
    assert_eq!(asked(&mut ws, SHORT).await, None);

    let (_, v) = w.refresh("s-rp-me", "").await;
    assert_eq!(state_of(&v, &d), "offline", "이 프로세스에는 없다");
    let n = asked(&mut ws, LONG).await.unwrap()["n"].clone();
    for p in [&w, &far] {
        p.reaches("s-rp-me", &d, "reading").await;
    }
    let r = report("team", json!([acct("a1", now_ms())]));
    answer(&mut ws, &n, r).await;
    for p in [&w, &far] {
        p.reaches("s-rp-me", &d, "done").await;
    }
}
