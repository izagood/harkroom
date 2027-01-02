//! 하네스 통과 기록(356)을 실제 스키마와 라우트로 본다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
//! 시험 하나가 프로세스 하나다(장치 env 가 프로세스에 하나다).
use axum::http::Method;
use harkroom_server::auth::{AuthPools, hash_token};
use harkroom_server::core::harness_pass::{self, PassState, Running, passed};
use harkroom_server::core::mcp::harness_pass_ask::handle;
use serde_json::{Value, json};
use setting_world::{World, build};
use std::sync::Arc;

mod common;
mod setting_world;

struct Room {
    x: World,
    /// 도는 턴의 원인 글.
    cause: String,
    test: String,
    review: String,
    /// 목록과 거두기만 띄운 서버.
    base: String,
}

/// 소유자가 워크스페이스 소유자이고, 시험 결과 글과 검토 글이 채널에 있는 곳.
async fn room(device: &str) -> Option<Room> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    // 장치는 처음 읽을 때 굳는다. 청하는 목록은 계정 id 라 계정이 선 뒤에 정한다.
    unsafe { std::env::set_var("HARKROOM_HARNESS_PASS", device) };
    let x = build(&url).await;
    unsafe { std::env::set_var("HARKROOM_SWITCH_TRIAL_OPENERS", &x.bot.id) };
    x.run(
        "update account set role = 'owner', is_admin = true where id = $1::uuid",
        &[&x.a.0.id],
    )
    .await;
    harness_pass::enable();
    let test = x.say(&x.a, None, "test results").await;
    let review = x.say(&x.b, None, "review").await;
    let cause = x.say(&x.a, None, "@sd-bot record it").await;
    x.turn(&x.bot, &cause).await;
    let base = lists(&x, x.pool.clone()).await;
    Some(Room {
        x,
        cause,
        test,
        review,
        base,
    })
}

async fn lists(x: &World, write: sqlx::PgPool) -> String {
    let st = PassState {
        read: x.pool.clone(),
        write: Some(write),
    };
    let auth = AuthPools {
        read: x.pool.clone(),
        write: Some(x.pool.clone()),
    };
    let cors = Arc::new(harkroom_server::cors::Cors::from_env_value(None));
    let app = harness_pass::routes(st, auth, cors).router;
    format!("http://{}", common::serve(app).await)
}

impl Room {
    fn line(&self, tested: &[&str]) -> Value {
        json!({
            "harness": "claude-code", "os": "macos", "item": "bridge", "adapter": 1,
            "minVersion": tested[0], "tested": tested,
            "testMessageId": self.test, "reviewMessageId": self.review,
        })
    }

    async fn call(&self, args: &Value) -> Value {
        let op = Some(self.x.operator.as_str());
        let out = handle(&self.x.st, &self.x.bot, args, op, Some(&self.cause))
            .await
            .expect("db error");
        let v: Value = serde_json::from_str(&out).unwrap();
        serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    async fn raise(&self, args: &Value) -> String {
        let v = self.call(args).await;
        assert_eq!(v["recorded"], false, "{v}");
        v["cardMessageId"].as_str().unwrap().to_owned()
    }

    async fn code(&self, args: &Value) -> String {
        let v = self.call(args).await;
        v["error"]["code"].as_str().unwrap_or_default().to_owned()
    }

    async fn press(&self, token: &str, card: &str, option: &str) -> (u16, String) {
        let path = format!("/channels/{}/messages/{card}/ask-answer", self.x.ch);
        let body = json!({ "optionId": option });
        let (s, b) = self.x.http(Method::POST, &path, token, body).await;
        let code = b["error"]["code"].as_str().unwrap_or_default().to_owned();
        (s, code)
    }

    async fn record(&self, args: &Value) {
        let card = self.raise(args).await;
        let got = self.press(&self.x.a.1, &card, "approve_once").await;
        assert_eq!(got.0, 200, "{got:?}");
    }

    async fn list(&self, token: &str) -> (u16, Value) {
        self.send(Method::GET, "/harness-passes", token).await
    }

    async fn revoke(&self, token: &str, id: &str) -> u16 {
        let path = format!("/harness-passes/{id}");
        self.send(Method::DELETE, &path, token).await.0
    }

    async fn send(&self, m: Method, path: &str, token: &str) -> (u16, Value) {
        let headers = [("authorization", token)];
        let (s, _, b) = common::send(&self.base, m, path, &headers, "").await;
        (s.as_u16(), serde_json::from_str(&b).unwrap_or(Value::Null))
    }

    async fn passed(&self, version: &str, os: &str, adapter: i32, item: &str) -> bool {
        let r = Running {
            harness: "claude-code",
            version,
            os,
            adapter,
        };
        let mut conn = self.x.pool.acquire().await.unwrap();
        passed(&mut conn, r, item).await.unwrap()
    }

    async fn ok(&self, version: &str) -> bool {
        self.passed(version, "macos", 1, "bridge").await
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(&self.x.pool)
            .await
            .unwrap()
    }

    async fn body(&self, card: &str) -> String {
        sqlx::query_scalar("select body from message where id = $1::uuid")
            .bind(card)
            .fetch_one(&self.x.pool)
            .await
            .unwrap()
    }

    async fn status(&self, card: &str) -> String {
        sqlx::query_scalar("select status from permission_request where card_message_id = $1::uuid")
            .bind(card)
            .fetch_one(&self.x.pool)
            .await
            .unwrap()
    }

    /// 아무것도 적히지 않았다.
    async fn untouched(&self) {
        assert_eq!(self.count("select count(*) from harness_pass").await, 0);
        let added = "select count(*) from audit_log where action = 'harness_pass.added'";
        assert_eq!(self.count(added).await, 0);
    }
}

#[tokio::test]
async fn a_pressed_card_records_exactly_what_it_says() {
    let Some(r) = room("on").await else { return };
    assert!(!r.ok("2.1.300").await, "no record means not passed");
    let mut line = r.line(&["2.1.300", "2.1.305"]);
    line["blocked"] = json!(["2.1.310"]);
    let card = r.raise(&line).await;
    let again = r.call(&line).await;
    assert_eq!(
        (&again["cardMessageId"], &again["alreadyWaiting"]),
        (&json!(card), &json!(true))
    );
    r.untouched().await;
    assert!(!r.ok("2.1.300").await, "a waiting card is not a record");
    let body = r.body(&card).await;
    for part in [
        "claude-code (macos)",
        "2.1.300 부터",
        "2.1.305",
        "막은 판 2.1.310",
        "연결 판: 1",
        &r.test,
        &r.review,
    ] {
        assert!(body.contains(part), "{part}: {body}");
    }

    assert_eq!(r.press(&r.x.a.1, &card, "approve_once").await.0, 200);
    assert_eq!(r.status(&card).await, "granted");
    for v in ["2.1.300", "2.1.307", "2.2.0"] {
        assert!(r.ok(v).await, "{v}");
    }
    for v in ["2.1.299", "2.1.310", "2.1.300-beta.1", "", "latest"] {
        assert!(!r.ok(v).await, "{v}");
    }
    // 다른 OS·연결 판·항목은 통과가 아니다.
    assert!(!r.passed("2.1.300", "linux", 1, "bridge").await);
    assert!(!r.passed("2.1.300", "macos", 2, "bridge").await);
    assert!(!r.passed("2.1.300", "macos", 1, "stage1").await);
    let (actor, detail): (String, Value) = sqlx::query_as(
        "select actor_id::text, detail from audit_log where action = 'harness_pass.added'",
    )
    .fetch_one(&r.x.pool)
    .await
    .unwrap();
    assert_eq!(actor, r.x.a.0.id);
    assert_eq!(detail["cardMessageId"], card.as_str());
    assert_eq!(detail["line"]["blocked"], json!(["2.1.310"]));
    assert_ne!(r.press(&r.x.a.1, &card, "approve_once").await.0, 200);
    assert_eq!(r.code(&line).await, "already_set");
}

#[tokio::test]
async fn a_new_record_replaces_the_one_in_its_place() {
    let Some(r) = room("on").await else { return };
    r.record(&r.line(&["2.1.300"])).await;
    let mut other = r.line(&["2.1.300"]);
    other["adapter"] = json!(2);
    r.record(&other).await;
    r.record(&r.line(&["2.1.320"])).await;
    assert!(!r.ok("2.1.300").await && r.ok("2.1.320").await);
    assert!(r.passed("2.1.300", "macos", 2, "bridge").await);
    let replaced = "select count(*) from harness_pass where end_reason = 'replaced'";
    assert_eq!(r.count(replaced).await, 1);
    assert_eq!(r.count("select count(*) from harness_pass").await, 3);
}

#[tokio::test]
async fn an_admin_revokes_at_once() {
    let Some(r) = room("on").await else { return };
    r.record(&r.line(&["2.1.300"])).await;
    let (s, b) = r.list(&r.x.a.1).await;
    assert_eq!(s, 200, "{b}");
    let id = b["passes"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(b["passes"][0]["endedAt"], Value::Null);
    let pat = "Bearer hp-pat";
    r.x.run(
        "insert into pat(token_hash, account_id, label) values ($1, $2::uuid, 't')",
        &[&hash_token("hp-pat"), &r.x.bot.id],
    )
    .await;
    // 에이전트는 admin 표시가 있어도 안 된다.
    r.x.run(
        "update account set role = 'admin', is_admin = true where id = $1::uuid",
        &[&r.x.bot.id],
    )
    .await;
    for who in [r.x.b.1.as_str(), pat] {
        assert_eq!(r.revoke(who, &id).await, 403);
        assert_eq!(r.list(who).await.0, 403);
    }
    assert!(r.ok("2.1.300").await);
    assert_eq!(r.revoke(&r.x.admin.1, "nope").await, 400);
    assert_eq!(r.revoke(&r.x.admin.1, &id).await, 204);
    assert!(!r.ok("2.1.300").await);
    assert_eq!(r.revoke(&r.x.admin.1, &id).await, 404);
    let (actor, detail): (String, Value) = sqlx::query_as(
        "select actor_id::text, detail from audit_log where action = 'harness_pass.revoked'",
    )
    .fetch_one(&r.x.pool)
    .await
    .unwrap();
    assert_eq!(actor, r.x.admin.0.id);
    assert_eq!(detail["line"]["tested"], json!(["2.1.300"]));
    let (_, b) = r.list(&r.x.admin.1).await;
    assert_eq!(b["passes"][0]["endReason"], "revoked");
}

#[tokio::test]
async fn only_the_signed_in_workspace_owner_of_the_agent_can_press() {
    let Some(r) = room("on").await else { return };
    let card = r.raise(&r.line(&["2.1.300"])).await;
    for who in [&r.x.b.1, &r.x.admin.1] {
        assert_eq!(r.press(who, &card, "approve_once").await.0, 403);
    }
    let role = "update account set role = $2 where id = $1::uuid";
    r.x.run(role, &[&r.x.a.0.id, "admin"]).await;
    assert_eq!(r.press(&r.x.a.1, &card, "approve_once").await.0, 403);
    assert_eq!(r.code(&r.line(&["2.1.301"])).await, "no_owner_to_ask");
    r.untouched().await;
    r.x.run(role, &[&r.x.a.0.id, "owner"]).await;
    assert_eq!(r.press(&r.x.a.1, &card, "approve_once").await.0, 200);
}

#[tokio::test]
async fn asking_needs_the_list_a_live_turn_and_two_messages_here() {
    let Some(r) = room("on").await else { return };
    let x = &r.x;
    let m = x.say(&x.a, None, "@sd-second record it").await;
    x.turn(&x.second, &m).await;
    let op = Some(x.operator.as_str());
    let line = r.line(&["2.1.300"]);
    let out = handle(&x.st, &x.second, &line, op, Some(&m)).await.unwrap();
    assert!(out.contains("not_opener"), "{out}");
    let out = handle(&x.st, &x.bot, &line, op, Some(&m)).await.unwrap();
    assert!(out.contains("no_live_turn"), "{out}");

    let mut same = line.clone();
    same["reviewMessageId"] = json!(r.test);
    assert_eq!(r.code(&same).await, "links_not_found");
    let mut gone = line.clone();
    gone["testMessageId"] = json!("11111111-1111-4111-8111-11111111aaaa");
    assert_eq!(r.code(&gone).await, "links_not_found");
    let mut codex = line.clone();
    codex["harness"] = json!("codex");
    assert_eq!(r.code(&codex).await, "bad_request");
    r.untouched().await;
}

#[tokio::test]
async fn a_change_after_the_card_records_nothing() {
    let Some(r) = room("on").await else { return };
    // 같은 자리에 다른 기록이 생겼다.
    let stale = r.raise(&r.line(&["2.1.300"])).await;
    r.record(&r.line(&["2.1.305"])).await;
    let got = r.press(&r.x.a.1, &stale, "approve_once").await;
    assert_eq!(got, (409, "harness_pass_changed".into()));
    assert_eq!(r.status(&stale).await, "obsolete");
    assert!(!r.ok("2.1.300").await);
    // 카드 글이 고쳐졌다.
    let edited = r.raise(&r.line(&["2.1.301"])).await;
    let sql = "update message set body = body || ' ' where id = $1::uuid";
    r.x.run(sql, &[&edited]).await;
    let got = r.press(&r.x.a.1, &edited, "approve_once").await;
    assert_eq!(got, (409, "card_edited".into()));
    // 검토 글이 지워졌다.
    let card = r.raise(&r.line(&["2.1.302"])).await;
    let sql = "update message set deleted_at = now() where id = $1::uuid";
    r.x.run(sql, &[&r.review]).await;
    let got = r.press(&r.x.a.1, &card, "approve_once").await;
    assert_eq!(got, (409, "links_not_found".into()));
    assert_eq!(r.count("select count(*) from harness_pass").await, 1);
    let refused = "select count(*) from audit_log where action = 'harness_pass.refused'";
    assert_eq!(r.count(refused).await, 3);
}

/// 기록이 없을 때 세운 카드는 그 사이 적고 거둔 뒤에 눌리지 않는다.
#[tokio::test]
async fn a_card_from_before_a_revoke_records_nothing() {
    let Some(r) = room("on").await else { return };
    let old = r.raise(&r.line(&["2.1.300", "2.1.305"])).await;
    r.record(&r.line(&["2.1.305"])).await;
    let (_, b) = r.list(&r.x.a.1).await;
    let id = b["passes"][0]["id"].as_str().unwrap().to_owned();
    assert_eq!(r.revoke(&r.x.a.1, &id).await, 204);
    let got = r.press(&r.x.a.1, &old, "approve_once").await;
    assert_eq!(got, (409, "harness_pass_changed".into()));
    assert!(!r.ok("2.1.305").await);
    // 새 카드는 거둔 것을 보이고, 누르면 적힌다.
    let card = r.raise(&r.line(&["2.1.306"])).await;
    let body = r.body(&card).await;
    assert!(
        body.contains("거둔 기록 있음: 2.1.305 부터") && body.contains("KST 에 거둠"),
        "{body}"
    );
    assert_eq!(r.press(&r.x.a.1, &card, "approve_once").await.0, 200);
    assert!(r.ok("2.1.306").await && !r.ok("2.1.305").await);
    // 바꾼 뒤에도 거둔 기록은 계속 보인다.
    let next = r.raise(&r.line(&["2.1.307"])).await;
    assert!(r.body(&next).await.contains("거둔 기록 있음: 2.1.305 부터"));
}

#[tokio::test]
async fn an_edited_linked_message_records_nothing() {
    let Some(r) = room("on").await else { return };
    let edit = "update message set body = body || '.' where id = $1::uuid";
    for id in [&r.test, &r.review] {
        let card = r.raise(&r.line(&["2.1.300"])).await;
        r.x.run(edit, &[id]).await;
        let got = r.press(&r.x.a.1, &card, "approve_once").await;
        assert_eq!(got, (409, "harness_pass_changed".into()));
    }
    r.untouched().await;
    // 적은 줄에는 그때의 본문이 남고, 그 뒤 고친 글은 다시 적을 수 있다.
    let line = r.line(&["2.1.300"]);
    r.record(&line).await;
    let same = "select count(*) from harness_pass h \
        join message t on t.id = h.test_message_id join message v on v.id = h.review_message_id \
        where h.ended_at is null and h.test_sha256 = encode(sha256(convert_to(t.body, 'UTF8')), 'hex') \
          and h.review_sha256 = encode(sha256(convert_to(v.body, 'UTF8')), 'hex')";
    assert_eq!(r.count(same).await, 1);
    assert_eq!(r.code(&line).await, "already_set");
    r.x.run(edit, &[&r.review]).await;
    assert_eq!(r.count(same).await, 0);
    r.record(&line).await;
    assert_eq!(r.count(same).await, 1);
}

#[tokio::test]
async fn the_card_says_when_one_account_wrote_both() {
    let Some(r) = room("on").await else { return };
    let note = "같은 계정이 썼다";
    let card = r.raise(&r.line(&["2.1.300"])).await;
    assert!(!r.body(&card).await.contains(note));
    let mut line = r.line(&["2.1.301"]);
    line["reviewMessageId"] = json!(r.x.say(&r.x.a, None, "my own review").await);
    let card = r.raise(&line).await;
    assert!(r.body(&card).await.contains(note));
}

/// 답하기 라우트 말고는 적을 길이 없다. 거절은 언제나 된다.
#[tokio::test]
async fn the_shared_approval_entry_refuses_this_kind() {
    use harkroom_server::core::decide_approve::{ApproveArgs, ApproveOutcome, decide_approve};
    let Some(r) = room("on").await else { return };
    let line = r.line(&["2.1.300"]);
    let card = r.raise(&line).await;
    let request: String = sqlx::query_scalar(
        "select id::text from permission_request where card_message_id = $1::uuid",
    )
    .bind(&card)
    .fetch_one(&r.x.pool)
    .await
    .unwrap();
    for option in ["approve", "approve_once"] {
        let args = ApproveArgs {
            agent_id: &r.x.bot.id,
            request_id: &request,
            actor_id: &r.x.a.0.id,
            option,
            has_once: false,
            once: None,
            bundle_message_id: None,
            mirror_message_id: None,
            chat: None,
        };
        let out = decide_approve(&r.x.pool, args).await;
        assert!(matches!(out, Ok(ApproveOutcome::Refused { .. })), "{out:?}");
    }
    r.untouched().await;
    assert_eq!(r.press(&r.x.a.1, &card, "deny").await.0, 200);
    assert_eq!(r.status(&card).await, "denied");
    r.untouched().await;
    assert_eq!(r.code(&line).await, "denied");
}

/// 기동 때 보는 쓰기 권한만 가진 역할로 누르고 거둘 수 있다.
#[tokio::test]
async fn the_checked_privileges_are_enough() {
    use harkroom_server::auth::{Auth, Via};
    use harkroom_server::core::ask::AskState;
    use harkroom_server::core::decide_routes::Taken;
    let Some(r) = room("on").await else { return };
    let card = r.raise(&r.line(&["2.1.300"])).await;
    let role = format!("hp_{}", std::process::id());
    let mut sql = vec![
        format!("create role {role} login password '{role}'"),
        format!("grant pg_read_all_data to {role}"),
    ];
    let (tables, sequences) = harness_pass::needed();
    for (target, what) in tables {
        sql.push(match target.split_once('.') {
            Some((t, c)) => format!("grant {what} ({c}) on {t} to {role}"),
            None => format!("grant {what} on {target} to {role}"),
        });
    }
    for (seq, what) in sequences {
        sql.push(format!("grant {what} on sequence {seq} to {role}"));
    }
    let run = async |list: Vec<String>| {
        for s in list {
            sqlx::query(sqlx::AssertSqlSafe(s))
                .execute(&r.x.pool)
                .await
                .unwrap();
        }
    };
    run(sql).await;
    let opts = (*r.x.pool.connect_options()).clone();
    let narrow = sqlx::PgPool::connect_with(opts.username(&role).password(&role))
        .await
        .unwrap();
    let st = AskState {
        read: r.x.pool.clone(),
        write: r.x.pool.clone(),
        deny: None,
        approve: Some(narrow.clone()),
        owner_notice: None,
    };
    let auth = Auth {
        account: Some(r.x.a.0.clone()),
        via: Some(Via::Session),
        ..Default::default()
    };
    match harness_pass::answer(&st, &r.x.a.0, &auth, &card, "approve_once").await {
        Taken::Done(out) => assert_eq!(out.status().as_u16(), 200),
        Taken::Hand => panic!("not taken"),
    }
    assert!(r.ok("2.1.300").await);
    let id: String = sqlx::query_scalar("select id::text from harness_pass")
        .fetch_one(&r.x.pool)
        .await
        .unwrap();
    let base = lists(&r.x, narrow.clone()).await;
    let headers = [("authorization", r.x.a.1.as_str())];
    let path = format!("/harness-passes/{id}");
    let (s, _, b) = common::send(&base, Method::DELETE, &path, &headers, "").await;
    assert_eq!(s.as_u16(), 204, "{b}");
    narrow.close().await;
    run(vec![
        format!("drop owned by {role}"),
        format!("drop role {role}"),
    ])
    .await;
}

/// 표를 읽지 못하면 통과가 아니라 오류다.
#[tokio::test]
async fn an_unreadable_table_is_an_error_not_a_pass() {
    let Some(r) = room("on").await else { return };
    r.record(&r.line(&["2.1.300"])).await;
    // 판이 아닌 글자가 든 줄은 아무 판도 통과시키지 않는다.
    r.x.run("update harness_pass set blocked = '{soon}'", &[])
        .await;
    assert!(!r.ok("2.1.300").await);
    r.x.run("drop table harness_pass", &[]).await;
    let mut conn = r.x.pool.acquire().await.unwrap();
    let what = Running {
        harness: "claude-code",
        version: "2.1.300",
        os: "macos",
        adapter: 1,
    };
    assert!(passed(&mut conn, what, "bridge").await.is_err());
}

/// 장치가 꺼져 있으면 새 표가 없어도 보통 카드의 답이 전과 같고, 적힌 기록은 그대로 거둘 수 있다.
#[tokio::test]
async fn with_the_device_off_nothing_can_be_added_but_records_can_be_revoked() {
    let Some(r) = room("off").await else { return };
    assert_eq!(r.code(&r.line(&["2.1.300"])).await, "harness_pass_off");
    let id: String = sqlx::query_scalar(
        "insert into harness_pass(harness, os, item, adapter, tested, test_message_id, review_message_id, \
            test_sha256, review_sha256) \
         values ('claude-code', 'macos', 'bridge', 1, '{2.1.300}', $1::uuid, $2::uuid, repeat('0', 64), repeat('0', 64)) returning id::text",
    )
    .bind(&r.test)
    .bind(&r.review)
    .fetch_one(&r.x.pool)
    .await
    .unwrap();
    assert!(r.ok("2.1.300").await);
    assert_eq!(r.revoke(&r.x.a.1, &id).await, 204);
    assert!(!r.ok("2.1.300").await);

    let drop = "drop table harness_pass, harness_pass_request";
    r.x.run(drop, &[]).await;
    let meta = json!({ "kind": "ask", "ask": { "to": { "kind": "human" },
        "options": [{ "id": "approve_once", "label": "x" }, { "id": "b", "label": "y" }] } });
    let plain: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, kind, body, meta, thread_root_id) \
         values ($1::uuid, $2::uuid, 'user', 'm', $3::jsonb, $4::uuid) returning id::text",
    )
    .bind(&r.x.ch)
    .bind(&r.x.bot.id)
    .bind(meta.to_string())
    .bind(&r.cause)
    .fetch_one(&r.x.pool)
    .await
    .unwrap();
    assert_eq!(r.press(&r.x.a.1, &plain, "approve_once").await.0, 200);
}
