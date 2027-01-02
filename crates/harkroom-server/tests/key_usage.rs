//! API 키 사용량(표 `key_usage`, 마이그 345)을 실제 Postgres 와 라우터로 — 키 주인만 읽는지, 같은 보고를 두 번 세지 않는지, 지우는 길이
//! 도는지. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다). 이름은 모두 지어낸 것이다.
mod common;

use axum::http::{Method, StatusCode};
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::account_delete::{Outcome, delete_human_account};
use harkroom_server::core::events::Hub;
use harkroom_server::core::key_usage::{MAX_MODELS_PER_DAY, fold, prune};
use harkroom_server::core::measure::{record_with, tag_turn_tokens, turn_tokens_event};
use harkroom_server::core::operator::{OpTiming, OperatorCore, router};
use harkroom_server::core::operator_hub::OperatorHub;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

struct World {
    admin: PgPool,
    write: PgPool,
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
    let auth = AuthPools {
        read: admin.clone(),
        write: Some(write.clone()),
    };
    let app = router(
        core,
        auth,
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let base = format!("http://{}", common::serve(app).await);
    Some(World { admin, write, base })
}

/// 에이전트 하나와 그 에이전트가 도는 기기·채널.
struct Bot {
    id: String,
    device: String,
    channel: String,
    message: String,
}

impl World {
    async fn one(&self, sql: &str, args: &[&str]) -> String {
        let mut q = sqlx::query_scalar::<_, String>(sqlx::AssertSqlSafe(sql.to_owned()));
        for a in args {
            q = q.bind(*a);
        }
        q.fetch_one(&self.admin).await.unwrap()
    }
    async fn run(&self, sql: &str, args: &[&str]) {
        let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
        for a in args {
            q = q.bind(*a);
        }
        q.execute(&self.admin).await.unwrap();
    }
    /// 세션 토큰은 `s-<handle>`.
    async fn human(&self, handle: &str, role: &str) -> String {
        let id = self
            .one(
                "insert into account(handle, display_name, kind, login_id, role, is_admin) \
                 values ($1, $1, 'human', $1, $2, $2 <> 'member') returning id::text",
                &[handle, role],
            )
            .await;
        self.run(
            "insert into session(token_hash, account_id, expires_at) values ($1, $2::uuid, now() + interval '1 day')",
            &[&hash_token(&format!("s-{handle}")), &id],
        )
        .await;
        id
    }
    /// 에이전트 토큰은 `p-<handle>`, 기기 토큰은 `hkop_<handle>`.
    async fn bot(&self, owner: &str, handle: &str) -> Bot {
        let id = self
            .one("insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text", &[handle])
            .await;
        self.run(
            "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
            &[&id, owner],
        )
        .await;
        self.run(
            "insert into pat(account_id, label, token_hash) values ($1::uuid, 't', $2)",
            &[&id, &hash_token(&format!("p-{handle}"))],
        )
        .await;
        let device = self
            .one(
                "insert into operator(owner_account_id, name, token_hash) values ($1::uuid, $2, $3) returning id::text",
                &[owner, handle, &hash_token(&format!("hkop_{handle}"))],
            )
            .await;
        let channel = self
            .one(
                "insert into channel(name, kind) values ($1, 'standard') returning id::text",
                &[handle],
            )
            .await;
        let message = self
            .one(
                "insert into message(channel_id, author_id, kind, body) values ($1::uuid, $2::uuid, 'user', 'hi') returning id::text",
                &[&channel, owner],
            )
            .await;
        Bot {
            id,
            device,
            channel,
            message,
        }
    }
    /// 키 연결 하나 — 돌려주는 것은 자격 줄 id.
    async fn key(&self, owner: &str, name: &str) -> String {
        let secret = self
            .one("insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text", &[name, owner])
            .await;
        let link = self
            .one(
                "insert into exec_key_link(name, base_url, secret_id, secret_name) \
                 values ($1, 'https://api.example.com', $2::uuid, $1) returning id::text",
                &[name, &secret],
            )
            .await;
        self.one(
            "insert into exec_credential(name, kind, harnesses, key_link_id) \
             values ($1, 'key', array['claude-code'], $2::uuid) returning id::text",
            &[name, &link],
        )
        .await
    }
    /// `ago` 전에 시작해 끝난 임대.
    async fn lease(&self, b: &Bot, cred: Option<&str>, ago: &str) -> String {
        let id = self
            .one(
                "insert into secret_turn_lease(token_hash, agent_id, operator_id, cause_message_id, channel_id, thread_root_id, \
                   created_at, expires_at, ended_at) \
                 values (gen_random_uuid()::text, $1::uuid, $2::uuid, $3::uuid, $4::uuid, $3::uuid, \
                   now() - $5::interval, now(), now() - $5::interval) returning id::text",
                &[&b.id, &b.device, &b.message, &b.channel, ago],
            )
            .await;
        if let Some(c) = cred {
            self.run(
                "update secret_turn_lease set credential_id = $2::uuid where id = $1::uuid",
                &[&id, c],
            )
            .await;
        }
        id
    }
    /// 그 임대가 비밀을 꺼내려 한 접근 기록 한 줄. `cred` 는 어느 키 연결의 비밀인지다.
    async fn access(&self, lease: &str, cred: &str, result: &str) {
        self.run(
            "insert into secret_access_log(secret_id, secret_name, turn_id, result, at) \
             select k.secret_id, k.secret_name, l.id, $3, l.created_at \
               from secret_turn_lease l, exec_credential c join exec_key_link k on k.id = c.key_link_id \
              where l.id = $1::uuid and c.id = $2::uuid",
            &[lease, cred, result],
        )
        .await;
    }
    /// 러너의 보고 하나를 서버의 길 그대로 적고, `ago` 전에 온 것으로 돌린다.
    async fn report(&self, b: &Bot, tokens: Value, ago: &str) {
        let e = turn_tokens_event(&b.id, &tokens).unwrap();
        record_with(&self.write, tag_turn_tokens(&self.admin, e).await).await;
        self.run(
            "update measure_event set created_at = now() - $1::interval where created_at > now() - interval '30 seconds'",
            &[ago],
        )
        .await;
    }
    async fn fold_all(&self) {
        while fold(&self.write).await.unwrap() {}
    }
    /// 새로 적은 옛 시각의 줄까지 다시 본다 — 커서만 되돌리고 표지는 그대로 둔다.
    async fn rewind(&self) {
        self.run(
            "update key_usage_cursor set upto = now() - interval '89 days'",
            &[],
        )
        .await;
    }
    async fn get(
        &self,
        token: &str,
        more: &[(&str, &str)],
        query: &str,
    ) -> (StatusCode, Value, String) {
        let auth = format!("Bearer {token}");
        let mut h = vec![("authorization", auth.as_str())];
        h.extend_from_slice(more);
        let path = format!("/accounts/me/key-usage{query}");
        let (s, heads, b) = common::send(&self.base, Method::GET, &path, &h, "").await;
        let cache = heads
            .get("cache-control")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        (s, serde_json::from_str(&b).unwrap_or(Value::Null), cache)
    }
    async fn mine(&self, handle: &str) -> Value {
        let (s, v, cache) = self.get(&format!("s-{handle}"), &[], "?days=30").await;
        assert_eq!((s, cache.as_str()), (StatusCode::OK, "no-store"));
        v
    }
}

fn attempt(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

#[tokio::test]
async fn only_the_key_owner_reads_even_when_someone_else_used_it() {
    let Some(w) = world().await else { return };
    let me = w.human("ku-me", "member").await;
    let other = w.human("ku-other", "member").await;
    w.human("ku-admin", "admin").await;
    let mine = w.bot(&me, "ku-bot").await;
    let theirs = w.bot(&other, "ku-guest").await;
    let (key, gone) = (w.key(&me, "ku-key").await, w.key(&me, "ku-gone").await);
    let foreign = w.key(&other, "ku-foreign").await;
    // 남의 에이전트가 내 키로 돌았다 — 키 주인에게 적힌다. 본문의 연결·키 칸은 읽지 않는다.
    for (b, k) in [(&mine, &gone), (&theirs, &key)] {
        let l = w.lease(b, Some(k), "2 hours").await;
        w.report(
            b,
            json!({ "input": 5, "output": 1, "model": "m1", "turnLeaseId": l,
                "credentialId": foreign, "credentialKind": "key", "ownerAccountId": other }),
            "2 hours",
        )
        .await;
    }
    // 연결이 없는 턴과 남의 임대를 적어 보낸 턴은 어디에도 적히지 않는다.
    let none = w.lease(&mine, None, "2 hours").await;
    let stolen = w.lease(&theirs, Some(&foreign), "2 hours").await;
    for l in [none, stolen] {
        w.report(
            &mine,
            json!({ "input": 900, "turnLeaseId": l, "credentialId": key }),
            "2 hours",
        )
        .await;
    }
    w.fold_all().await;
    w.run("delete from exec_credential where id = $1::uuid", &[&gone])
        .await;

    let v = w.mine("ku-me").await;
    let keys = v["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 2, "{v}");
    assert_eq!(
        (&keys[0]["credentialId"], &keys[0]["name"]),
        (&json!(key), &json!("ku-key"))
    );
    assert_eq!(keys[0]["models"][0]["input"], 5);
    assert_eq!(
        (&keys[1]["deleted"], &keys[1]["name"]),
        (&json!(true), &Value::Null)
    );
    assert_eq!(v["deletedKeyUsedRecently"], true);
    assert!(
        !v.to_string().contains("ku-gone"),
        "지운 키의 이름은 남지 않는다"
    );

    let v = w.mine("ku-other").await;
    assert_eq!(v["keys"].as_array().unwrap().len(), 1);
    assert_eq!(
        (&v["keys"][0]["credentialId"], &v["keys"][0]["models"]),
        (&json!(foreign), &json!([]))
    );
    // 관리자도 제 것만(없음) 본다 — 지운 키의 줄도 같다.
    let v = w.mine("ku-admin").await;
    assert_eq!(
        (&v["keys"], &v["deletedKeyUsedRecently"]),
        (&json!([]), &json!(false))
    );

    w.run(
        "insert into agent_assignment(agent_id, operator_id, assigned_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&mine.id, &mine.device, &me],
    )
    .await;
    let as_bot = [("x-harkroom-agent", mine.id.as_str())];
    for (t, more) in [
        ("p-ku-bot", &[][..]),
        ("hkop_ku-bot", &[][..]),
        ("hkop_ku-bot", &as_bot[..]),
    ] {
        let (s, v, cache) = w.get(t, more, "").await;
        assert_eq!(
            (s, cache.as_str()),
            (StatusCode::FORBIDDEN, "no-store"),
            "{t} {v}"
        );
    }
    assert_eq!(w.get("nope", &[], "").await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        w.get("s-ku-me", &[], "?days=90").await.0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn a_report_counts_once_and_retries_and_models_count_apart() {
    let Some(w) = world().await else { return };
    let me = w.human("kc-me", "member").await;
    let b = w.bot(&me, "kc-bot").await;
    let key = w.key(&me, "kc-key").await;
    let l = w.lease(&b, Some(&key), "3 hours").await;
    let body = |n: u32| {
        json!({ "input": 30, "output": 3, "turnLeaseId": l, "attemptId": attempt(n), "models": [
            { "model": "big", "input": 20, "output": 2 },
            { "model": "MiniMax-M2", "input": 10, "output": 1, "cacheRead": 10 },
        ]})
    };
    // 같은 시도가 두 번 오고, 다시 시도한 것이 하나 더 온다.
    for n in [1, 1, 2] {
        w.report(&b, body(n), "3 hours").await;
    }
    w.access(&l, &key, "granted").await;
    // 토큰이 0 인 턴은 턴으로도 「기록 없음」으로도 세지 않는다. 기록이 없는 턴은 하나다.
    let zero = w.lease(&b, Some(&key), "3 hours").await;
    w.report(
        &b,
        json!({ "input": 0, "output": 0, "turnLeaseId": zero }),
        "3 hours",
    )
    .await;
    w.access(&zero, &key, "granted").await;
    // 키를 두 번 받아도 턴은 하나다.
    let silent = w.lease(&b, Some(&key), "3 hours").await;
    for _ in 0..2 {
        w.access(&silent, &key, "granted").await;
    }
    // 키를 받지 못하고 끝난 턴은 「기록 없음」이 아니다 — 기록이 없거나, 거절됐거나, 다른 비밀만 받았다.
    let other = w.key(&me, "kc-other").await;
    w.lease(&b, Some(&key), "3 hours").await;
    let denied = w.lease(&b, Some(&key), "3 hours").await;
    w.access(&denied, &key, "denied").await;
    let elsewhere = w.lease(&b, Some(&key), "3 hours").await;
    w.access(&elsewhere, &other, "granted").await;
    w.fold_all().await;
    let check = |v: &Value| {
        let k = &v["keys"][0];
        assert_eq!(
            (&k["turns"], &k["turnsWithoutTokens"]),
            (&json!(1), &json!(1)),
            "{v}"
        );
        let m = k["models"].as_array().unwrap();
        assert_eq!(m.len(), 2);
        assert_eq!(
            (&m[0]["model"], &m[0]["input"], &m[0]["turns"]),
            (&json!("big"), &json!(40), &json!(1))
        );
        assert_eq!(
            (&m[1]["input"], &m[1]["cacheRead"], &m[1]["output"]),
            (&json!(0), &json!(20), &json!(2))
        );
        assert!(m[1]["lastUsedAt"].is_string());
    };
    check(&w.mine("kc-me").await);
    // 같은 보고가 나중에 다시 와도 그대로다.
    w.report(&b, body(2), "2 hours").await;
    w.rewind().await;
    w.run(
        "delete from measure_event where detail->>'attemptId' is null",
        &[],
    )
    .await;
    w.fold_all().await;
    check(&w.mine("kc-me").await);
}

#[tokio::test]
async fn old_runner_rows_are_filled_in_without_the_attempt_id() {
    let Some(w) = world().await else { return };
    let me = w.human("ko-me", "member").await;
    let b = w.bot(&me, "ko-bot").await;
    let (key, gone) = (w.key(&me, "ko-key").await, w.key(&me, "ko-gone").await);
    let old = w.lease(&b, Some(&key), "20 days").await;
    // 시도 번호가 없으면 줄마다 센다 — 한 임대의 두 줄은 다시 시도한 것이다. 턴은 하나다.
    for n in [1, 2] {
        w.report(
            &b,
            json!({ "model": "m", "input": n, "turnLeaseId": old }),
            "20 days",
        )
        .await;
    }
    let ancient = w.lease(&b, Some(&key), "95 days").await;
    w.report(
        &b,
        json!({ "model": "m", "input": 99, "turnLeaseId": ancient }),
        "95 days",
    )
    .await;
    // 접어 넣기 전에 지운 연결의 옛 기록은 주인을 확인할 수 없어 채우지 않는다.
    let lost = w.lease(&b, Some(&gone), "20 days").await;
    w.report(
        &b,
        json!({ "model": "m", "input": 77, "turnLeaseId": lost }),
        "20 days",
    )
    .await;
    w.run("delete from exec_credential where id = $1::uuid", &[&gone])
        .await;
    w.fold_all().await;
    let v = w.mine("ko-me").await;
    assert_eq!(v["keys"].as_array().unwrap().len(), 1, "{v}");
    let m = &v["keys"][0]["models"][0];
    assert_eq!((&m["input"], &m["turns"]), (&json!(3), &json!(1)));
    assert_eq!(v["countedSince"].as_str().unwrap().len(), 10);
    // 고른 기간 밖이면 수는 없고 「마지막 사용」만 있다.
    let (_, v, _) = w.get("s-ko-me", &[], "?days=7").await;
    assert_eq!(v["keys"][0]["models"], json!([]));
    assert!(v["keys"][0]["lastUsedAt"].is_string());
}

/// 보고는 임대가 끝나고 하루 안에 온 것만 센다. 끝은 끝낸 때와 만료 중 이른 쪽이고, 지난 기록을 채울 때도 같다.
#[tokio::test]
async fn reports_count_until_a_day_after_the_lease_ends() {
    let Some(w) = world().await else { return };
    let me = w.human("kl-me", "member").await;
    let key = w.key(&me, "kl-key").await;
    // (끝낸 때, 만료, 보고가 온 때, 세는가) — 모두 「몇 시간 전」이고 음수는 앞으로다.
    let cases: [(Option<i32>, i32, i32, bool); 9] = [
        (Some(50), 49, 50, true),    // 끝나자마자
        (Some(50), 49, 51, true),    // 끝나기 전(다시 시도하기 전의 보고)
        (Some(50), 49, 27, true),    // 23시간 뒤
        (Some(50), 49, 25, false),   // 25시간 뒤
        (None, -1, 1, true),         // 아직 도는 임대
        (None, 50, 27, true),        // 끝냄 없이 만료되고 23시간 뒤
        (None, 50, 25, false),       // 끝냄 없이 만료되고 25시간 뒤
        (Some(26), 50, 25, false),   // 만료된 뒤에 끝낸 것은 만료부터 센다
        (Some(480), 479, 480, true), // 스무 날 전 — 채우기
    ];
    let mut want = 0;
    for (i, (ended, expires, at, counts)) in cases.into_iter().enumerate() {
        let b = w.bot(&me, &format!("kl-bot{i}")).await;
        let l = w.lease(&b, Some(&key), "20 days").await;
        w.run(
            "update secret_turn_lease set created_at = now() - interval '481 hours', \
               ended_at = now() - nullif($2, '')::interval, expires_at = now() - $3::interval where id = $1::uuid",
            &[
                &l,
                &ended.map(|h| format!("{h} hours")).unwrap_or_default(),
                &format!("{expires} hours"),
            ],
        )
        .await;
        let n = 1i64 << i;
        want += if counts { n } else { 0 };
        w.report(
            &b,
            json!({ "model": "m", "input": n, "turnLeaseId": l, "attemptId": attempt(i as u32) }),
            &format!("{at} hours"),
        )
        .await;
    }
    w.fold_all().await;
    let v = w.mine("kl-me").await;
    // 자리마다 다른 2의 거듭제곱이라 합만 봐도 무엇이 빠지고 더해졌는지 안다.
    assert_eq!(v["keys"][0]["models"][0]["input"], json!(want), "{v}");
}

/// 한 번에 300줄까지만 접고, 나눠 접어도 한 줄도 빠지거나 겹치지 않는다.
#[tokio::test]
async fn a_long_backlog_is_folded_in_small_steps() {
    let Some(w) = world().await else { return };
    let me = w.human("ks-me", "member").await;
    let b = w.bot(&me, "ks-bot").await;
    let key = w.key(&me, "ks-key").await;
    let l = w.lease(&b, Some(&key), "3 hours").await;
    w.run(
        "insert into measure_event (kind, account_id, value, detail, created_at) \
         select 'turn.tokens', $1::uuid, 1, jsonb_build_object('model', 'm', 'input', 1, 'turnLeaseId', $2::text, \
             'attemptId', gen_random_uuid()::text, 'credentialId', $3::text, 'credentialKind', 'key'), \
           now() - interval '2 hours' + make_interval(secs => i) from generate_series(1, 700) i",
        &[&b.id, &l, &key],
    )
    .await;
    let mut steps = vec![];
    let mut before = 0;
    while fold(&w.write).await.unwrap() {
        let sum: i64 = sqlx::query_scalar("select coalesce(sum(input), 0)::int8 from key_usage")
            .fetch_one(&w.admin)
            .await
            .unwrap();
        if sum > before {
            steps.push(sum - before);
        }
        before = sum;
    }
    assert_eq!(before, 700, "{steps:?}");
    assert!(steps.iter().all(|n| *n <= 300), "{steps:?}");
}

#[tokio::test]
async fn made_up_model_names_do_not_grow_the_table() {
    let Some(w) = world().await else { return };
    let me = w.human("km-me", "member").await;
    let b = w.bot(&me, "km-bot").await;
    let key = w.key(&me, "km-key").await;
    let l = w.lease(&b, Some(&key), "3 hours").await;
    for i in 0..6 {
        let models: Vec<Value> = (0..16)
            .map(|j| json!({ "model": format!("m\u{7}{i}-{j}"), "input": 1 }))
            .collect();
        w.report(
            &b,
            json!({ "input": 16, "turnLeaseId": l, "attemptId": attempt(i), "models": models }),
            "3 hours",
        )
        .await;
    }
    w.fold_all().await;
    let (rows, sum, longest): (i64, i64, i64) = sqlx::query_as(
        "select count(*), sum(input)::int8, count(*) filter (where model ~ '[[:cntrl:]]') from key_usage",
    )
    .fetch_one(&w.admin)
    .await
    .unwrap();
    assert_eq!((rows, sum, longest), (MAX_MODELS_PER_DAY + 1, 96, 0));
}

#[tokio::test]
async fn deleting_the_account_and_ninety_days_remove_the_rows() {
    let Some(w) = world().await else { return };
    let me = w.human("kd-me", "member").await;
    let other = w.human("kd-other", "member").await;
    // 에이전트가 있으면 계정을 지울 수 없어 남의 에이전트로 쓴다.
    let b = w.bot(&other, "kd-bot").await;
    for owner in [&me, &other] {
        let key = w.key(owner, &format!("kd-{}", &owner[..8])).await;
        let l = w.lease(&b, Some(&key), "3 hours").await;
        w.report(
            &b,
            json!({ "model": "m", "input": 1, "turnLeaseId": l }),
            "3 hours",
        )
        .await;
    }
    w.fold_all().await;
    let count = async |owner: &str| {
        sqlx::query_scalar::<_, i64>(
            "select (select count(*) from key_usage where owner_account_id = $1::uuid) \
                  + (select count(*) from key_usage_day where owner_account_id = $1::uuid)",
        )
        .bind(owner)
        .fetch_one(&w.admin)
        .await
        .unwrap()
    };
    assert_eq!((count(&me).await, count(&other).await), (2, 2));
    assert!(matches!(
        delete_human_account(&w.admin, &me).await.unwrap(),
        Outcome::Deleted { .. }
    ));
    assert_eq!((count(&me).await, count(&other).await), (0, 2));

    // 지운 키의 줄도 같은 정리에 걸린다.
    w.run("delete from exec_credential where kind = 'key'", &[])
        .await;
    for (days, left) in [("89", 2), ("90", 0)] {
        for t in ["key_usage", "key_usage_day"] {
            w.run(
                &format!("update {t} set day = (now() at time zone 'Asia/Seoul')::date - $1::int"),
                &[days],
            )
            .await;
        }
        prune(&w.write).await.unwrap();
        assert_eq!(count(&other).await, left, "{days}");
    }
}

#[tokio::test]
async fn without_the_grant_it_says_off_instead_of_failing() {
    let Some(w) = world().await else { return };
    w.human("kf-me", "member").await;
    assert_eq!(w.mine("kf-me").await["enabled"], true);
    if std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").is_err() {
        return;
    }
    let role: String = sqlx::query_scalar("select current_user::text")
        .fetch_one(&w.write)
        .await
        .unwrap();
    w.run(&format!("revoke insert on key_usage from \"{role}\""), &[])
        .await;
    // 켜진 것은 프로세스가 기억한다 — 거둔 것은 다시 띄운 뒤에 듣는다. 읽지 못한 것은 꺼짐과 다르게 500 이다.
    assert_eq!(w.mine("kf-me").await["enabled"], true);
    w.run("alter table key_usage rename to key_usage_x", &[])
        .await;
    assert_eq!(
        w.get("s-kf-me", &[], "").await.0,
        StatusCode::INTERNAL_SERVER_ERROR
    );
}

#[tokio::test]
async fn it_is_off_when_the_grant_was_never_given() {
    let Some(w) = world().await else { return };
    if std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL").is_err() {
        return;
    }
    w.human("kg-me", "member").await;
    let role: String = sqlx::query_scalar("select current_user::text")
        .fetch_one(&w.write)
        .await
        .unwrap();
    w.run(&format!("revoke insert on key_usage from \"{role}\""), &[])
        .await;
    assert_eq!(w.mine("kg-me").await, json!({ "enabled": false }));
}

#[tokio::test]
async fn an_oversized_report_is_refused_before_it_is_parsed() {
    use harkroom_server::core::account_keys_activity::{
        ACTIVITY_MAX_BYTES, KeysActivityState, routes,
    };
    let Some(w) = world().await else { return };
    let me = w.human("kb-me", "member").await;
    w.bot(&me, "kb-bot").await;
    let app = routes(
        KeysActivityState {
            write: w.admin.clone(),
        },
        AuthPools {
            read: w.admin.clone(),
            write: Some(w.admin.clone()),
        },
        Arc::new(harkroom_server::cors::Cors::from_env_value(None)),
    );
    let base = format!("http://{}", common::serve(app.router).await);
    let h = [
        ("authorization", "Bearer p-kb-bot"),
        ("content-type", "application/json"),
    ];
    // 큰 쪽은 JSON 도 아니다 — 풀었다면 400 이다.
    let big = "x".repeat(ACTIVITY_MAX_BYTES + 1);
    for (body, want) in [
        (r#"{"tokens":{"input":1}}"#, StatusCode::OK),
        ("x", StatusCode::BAD_REQUEST),
        (big.as_str(), StatusCode::PAYLOAD_TOO_LARGE),
    ] {
        let (s, _, b) = common::send(&base, Method::POST, "/agent/activity", &h, body).await;
        assert_eq!(s, want, "{b}");
    }
}
