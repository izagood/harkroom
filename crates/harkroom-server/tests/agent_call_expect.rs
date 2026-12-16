//! U1 — `agent.call` 의 `expect`(report·reply)가 호출 게이트를 지난 대상에게만 의무를 세우는지, `reply` 의무가 담당의 첫 답글로
//! 닫히는지, 새 부름이 **같은 넘긴 쪽**의 앞 의무만 대체하는지를 실제 스키마에서 본다.
//! U3 — `expect` 를 비운 부름은 `report` 의무이고, 스레드 없이 비우면 아무것도 쓰지 않고 거절되는지도 본다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `db-tests` 잡이 넘긴다).
use harkroom_server::auth::Account;
use harkroom_server::core::mcp::msg_post::{activate_called_step, answer, answer_call};
use harkroom_server::core::msg_post::PostState;
use harkroom_server::core::work_route::route_with;
use serde_json::{Value, json};
use sqlx::PgPool;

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

async fn agent(pool: &PgPool, handle: &str, owner: &Account, online: bool) -> Account {
    let a = mk(pool, handle, "agent").await;
    sqlx::query(
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, 'owner', $2::uuid)",
    )
    .bind(&a.id)
    .bind(&owner.id)
    .execute(pool)
    .await
    .unwrap();
    if online {
        sqlx::query(
            "insert into agent_presence(account_id, expires_at) values ($1::uuid, now() + interval '5 minutes')",
        )
        .bind(&a.id)
        .execute(pool)
        .await
        .unwrap();
    }
    a
}

/// (위임 id, 넘긴 쪽, 닫는 조건, 담당, 결말 — 열려 있으면 없음) — 이 스레드의 의무 행 전부, 세운 순서로.
type Row = (String, String, String, String, Option<String>);

async fn rows(pool: &PgPool, root: &str) -> Vec<Row> {
    sqlx::query_as(
        "select d.id::text, d.lead_account_id::text, d.close_on, i.delegate_account_id::text, i.outcome \
           from team_delegation d join team_delegation_item i on i.delegation_id = d.id \
          where d.thread_root_id = $1::uuid order by d.created_at, d.id",
    )
    .bind(root)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// 위임 글의 `meta.delegation` — DB 에 지금 적힌 그대로.
async fn deleg_meta(pool: &PgPool, message_id: &str) -> Value {
    let text: String =
        sqlx::query_scalar("select (meta->'delegation')::text from message where id = $1::uuid")
            .bind(message_id)
            .fetch_one(pool)
            .await
            .unwrap();
    serde_json::from_str(&text).unwrap()
}

/// 도구 결과(`content[0].text`)의 안쪽 JSON.
fn inner(result: &str) -> Value {
    let v: Value = serde_json::from_str(result).unwrap();
    serde_json::from_str(v["content"][0]["text"].as_str().unwrap()).unwrap()
}

#[tokio::test]
async fn expect_makes_obligations_only_for_gate_passed_targets() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let st = PostState {
        read: pool.clone(),
        write: pool.clone(),
        implicit_ok: true,
    };
    let alice = mk(&pool, "ce-alice", "human").await;
    let bob = mk(&pool, "ce-bob", "human").await;
    let me = agent(&pool, "ce-me", &alice, true).await;
    let other = agent(&pool, "ce-other", &alice, true).await;
    let mate = agent(&pool, "ce-mate", &alice, true).await;
    // 남의 에이전트(범위 owner) — 호출 게이트가 막는다. 접속은 해 있다.
    let closed = agent(&pool, "ce-closed", &bob, true).await;
    // 접속하지 않은 에이전트.
    let away = agent(&pool, "ce-away", &alice, false).await;
    let channel: String = sqlx::query_scalar(
        "insert into channel(name, kind, visibility, created_by) values ('ce-ch', 'standard', 'public', $1::uuid) returning id::text",
    )
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let root: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
    )
    .bind(&channel)
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let call = |who: &Account, extra: Value| {
        let mut args = json!({ "channelId": channel, "threadRootId": root, "body": "해 줘" });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (st, who) = (&st, who.clone());
        async move {
            answer_call(st, &who, &args, None, None, false, true, false)
                .await
                .expect("answered")
        }
    };
    let say = |who: &Account, body: &str| {
        let args = json!({ "channelId": channel, "threadRootId": root, "body": body });
        let (st, who) = (&st, who.clone());
        async move {
            answer(st, &who, &args, None, None, false)
                .await
                .expect("posted")
        }
    };

    // 꼴 거절 — 아무것도 쓰지 않는다.
    let no_thread = answer_call(
        &st,
        &me,
        &json!({ "channelId": channel, "body": "x", "to": ["ce-mate"], "expect": "report" }),
        None,
        None,
        false,
        true,
        false,
    )
    .await
    .expect("answered");
    assert!(no_thread.contains("bad_request"), "{no_thread}");
    // U3 — 스레드 없이 `expect` 를 비운 부름도 거절이다(의무 없는 글로 낮춰 세우지 않는다). 문구가 두 길을 알려 준다.
    let bare = answer_call(
        &st,
        &me,
        &json!({ "channelId": channel, "body": "x", "to": ["ce-mate"] }),
        None,
        None,
        false,
        true,
        false,
    )
    .await
    .expect("answered");
    assert!(bare.contains("bad_request"), "{bare}");
    assert!(
        bare.contains("threadRootId") && bare.contains("none"),
        "{bare}"
    );
    let top: i64 = sqlx::query_scalar(
        "select count(*) from message where channel_id = $1::uuid and thread_root_id is null and author_id = $2::uuid",
    )
    .bind(&channel)
    .bind(&me.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(top, 0, "거절된 부름은 채널 최상위에 글을 남기지 않는다");
    let stray = call(
        &me,
        json!({ "to": ["ce-mate"], "expect": "none", "deadlineSec": 60 }),
    )
    .await;
    assert!(stray.contains("bad_request"), "{stray}");
    let one = call(
        &me,
        json!({ "to": ["ce-mate"], "expect": "reply", "planGroupId": "g1" }),
    )
    .await;
    assert!(one.contains("bad_request"), "{one}");
    // 게이트가 막는 대상뿐 · 접속하지 않은 대상뿐 — 글도 의무도 없다.
    let denied = call(&me, json!({ "to": ["ce-closed"], "expect": "reply" })).await;
    assert!(denied.contains("not_invokable"), "{denied}");
    let offline = call(&me, json!({ "to": ["ce-away"], "expect": "report" })).await;
    assert!(offline.contains("unreachable"), "{offline}");
    assert!(rows(&pool, &root).await.is_empty());
    let posted: i64 =
        sqlx::query_scalar("select count(*) from message where thread_root_id = $1::uuid")
            .bind(&root)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(posted, 0);

    // 묻기(`reply`) — 게이트를 지난 대상에게만 의무가 선다. 막힌 대상·접속하지 않은 대상은 `notCalled` 에만 실린다.
    let asked = call(
        &me,
        json!({ "to": ["ce-mate", "ce-closed", "ce-away"], "expect": "reply", "deadlineSec": 120 }),
    )
    .await;
    let v = inner(&asked);
    assert!(v["delegationId"].is_string(), "{asked}");
    // N9f — 위임 기한은 걷었다: `deadlineSec` 을 줘도 받기만 하고 답에 기한을 싣지 않는다.
    assert!(v.get("deadlineAt").is_none(), "{asked}");
    assert_eq!(v["expect"], "reply", "{asked}");
    assert_eq!(v["called"], json!([mate.id]), "{asked}");
    let why = |h: &str| {
        v["notCalled"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["handle"] == h)
            .map(|x| x["reason"].as_str().unwrap().to_owned())
    };
    assert_eq!(why("ce-closed").as_deref(), Some("gate_denied"), "{asked}");
    assert_eq!(why("ce-away").as_deref(), Some("unreachable"), "{asked}");
    // 그 글은 위임 글이고(`meta.kind`), 열린 담당은 지난 대상 하나다.
    assert_eq!(v["message"]["meta"]["kind"], "delegation", "{asked}");
    assert_eq!(
        v["message"]["meta"]["delegation"]["open"],
        json!([mate.id]),
        "{asked}"
    );
    // 세울 때 담당 칸(`assigned`)도 같은 담당으로 선다 — 닫힌 뒤에도 남는 칸이다(아래).
    assert_eq!(
        v["message"]["meta"]["delegation"]["assigned"],
        json!([mate.id]),
        "{asked}"
    );
    let asked_id = v["message"]["id"].as_str().unwrap().to_owned();
    let r = rows(&pool, &root).await;
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(
        (r[0].1.as_str(), r[0].2.as_str(), r[0].3.as_str(), &r[0].4),
        (me.id.as_str(), "reply", mate.id.as_str(), &None)
    );
    // 담당의 부름은 위임 부름이고, 막힌 대상·접속하지 않은 대상에게는 부름이 없다.
    let inbox: Vec<(String, String)> =
        // 사람 부름은 inbox, 에이전트 부름은 깨움 행(E3-5)에 있다.
        sqlx::query_as("select account_id::text, reason from inbox where message_id = $1::uuid \
                        union all select account_id::text, reason from wake where message_id = $1::uuid and state <> 'canceled'")
            .bind(v["message"]["id"].as_str().unwrap())
            .fetch_all(&pool)
            .await
            .unwrap();
    assert!(
        inbox.contains(&(mate.id.clone(), "team_delegated".to_owned())),
        "{inbox:?}"
    );
    assert!(
        inbox.iter().all(|(a, _)| *a != closed.id && *a != away.id),
        "{inbox:?}"
    );

    // 넘긴 쪽의 글은 닫지 않는다. 담당의 첫 답글이 닫는다.
    say(&me, "덧붙임").await;
    assert_eq!(rows(&pool, &root).await[0].4, None);
    say(&mate, "답").await;
    let r = rows(&pool, &root).await;
    assert_eq!(r[0].4.as_deref(), Some("reported"), "{r:?}");
    // 담당의 답으로 닫히면 열린 목록은 비지만 담당 칸은 남는다. 나머지 칸도 세운 그대로다(닫는 길은 `open` 만 고친다).
    assert_eq!(
        deleg_meta(&pool, &asked_id).await,
        json!({ "to": ["ce-mate"], "open": [], "assigned": [mate.id], "unreachable": ["ce-away"], "closeOn": "reply" }),
    );

    // 일 넘기기(`report`) — 보통 답글로는 닫히지 않는다.
    let handed = call(&me, json!({ "to": ["@ce-mate"], "expect": "report" })).await;
    assert_eq!(inner(&handed)["expect"], "report", "{handed}");
    let handed_id = inner(&handed)["message"]["id"].as_str().unwrap().to_owned();
    say(&mate, "하는 중").await;
    let r = rows(&pool, &root).await;
    assert_eq!(r.len(), 2, "{r:?}");
    assert_eq!((r[1].2.as_str(), &r[1].4), ("report", &None), "{r:?}");

    // 다른 넘긴 쪽이 같은 담당을 불러도 내 의무는 열린 채다 — 대체는 같은 넘긴 쪽의 앞 의무만.
    call(&other, json!({ "to": ["ce-mate"], "expect": "report" })).await;
    let r = rows(&pool, &root).await;
    assert_eq!(r.len(), 3, "{r:?}");
    assert_eq!(r[1].4, None, "남의 새 부름이 내 의무를 닫지 않는다: {r:?}");
    assert_eq!((r[2].1.as_str(), &r[2].4), (other.id.as_str(), &None));
    // 내가 다시 부르면 내 앞 의무만 대체된다.
    call(&me, json!({ "to": ["ce-mate"], "expect": "report" })).await;
    let r = rows(&pool, &root).await;
    assert_eq!(r.len(), 4, "{r:?}");
    assert_eq!(r[1].4.as_deref(), Some("closed"), "{r:?}");
    assert_eq!(r[2].4, None, "{r:?}");
    // 새 위임으로 대체된 앞 글 — 열린 목록은 비고 담당 칸은 남는다(도는 턴은 이 칸으로 「나에게 건 위임이었나」를 안다).
    assert_eq!(
        deleg_meta(&pool, &handed_id).await,
        json!({ "to": ["ce-mate"], "open": [], "assigned": [mate.id], "unreachable": [], "closeOn": "report" }),
    );
    assert_eq!((r[3].1.as_str(), &r[3].4), (me.id.as_str(), &None));

    // 의무 없는 부름(`expect: "none"`)은 의무도 위임 글도 아니다.
    let plain = call(&me, json!({ "to": ["ce-mate"], "expect": "none" })).await;
    let v = inner(&plain);
    assert!(v.get("delegationId").is_none(), "{plain}");
    assert!(v["message"]["meta"].get("kind").is_none(), "{plain}");
    assert_eq!(rows(&pool, &root).await.len(), 4);
    // 알리기 부름은 받은 에이전트에게 작업(목적)을 세우지 않는다 — 표지가 글에 남고, 라우팅은 빈 목록이다.
    // 작업이 없으면 목적 루프가 잡을 목적이 없어 「목적을 다시 알림」 예약도 서지 않는다.
    assert_eq!(v["message"]["meta"]["callExpect"], "none", "{plain}");
    let plain_id = v["message"]["id"].as_str().unwrap().to_owned();
    let made = route_with(&pool, &plain_id, std::slice::from_ref(&mate.id))
        .await
        .unwrap();
    assert!(made.is_empty(), "{made:?}");
    let works = |id: String| {
        let pool = pool.clone();
        async move {
            sqlx::query_scalar::<_, i64>(
                "select count(*) from work w join work_event e on e.work_id = w.id \
                  where e.payload->>'messageId' = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(works(plain_id.clone()).await, 0);
    // 표지 없는 보통 글(알림이 아닌 글)은 예전처럼 라우팅된다.
    let said = inner(&say(&alice, "그냥 글").await);
    let said_id = said["message"]["id"].as_str().unwrap().to_owned();
    assert!(
        said["message"]["meta"].get("callExpect").is_none(),
        "{said}"
    );
    let made = route_with(&pool, &said_id, std::slice::from_ref(&mate.id))
        .await
        .unwrap();
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(works(said_id).await, 1);

    // U3 — `expect` 를 비우면 일 넘기기(`report`)다: 의무가 서고, 내 앞 의무를 대체한다.
    // 기한 칸은 판단에 안 쓰지만 옛 판(롤링·되돌리기)이 not null 로 읽으므로 아무 값으로 채운다 — N9f 1단계.
    let omitted = call(&me, json!({ "to": ["ce-mate"] })).await;
    let v = inner(&omitted);
    assert!(v["delegationId"].is_string(), "{omitted}");
    assert_eq!(v["expect"], "report", "{omitted}");
    assert_eq!(v["message"]["meta"]["kind"], "delegation", "{omitted}");
    let has_deadline: bool = sqlx::query_scalar(
        "select deadline_at is not null from team_delegation where id = $1::uuid",
    )
    .bind(v["delegationId"].as_str().unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(has_deadline, "옛 판이 읽도록 기한 칸은 계속 채운다");
    let r = rows(&pool, &root).await;
    assert_eq!(r.len(), 5, "{r:?}");
    assert_eq!(r[3].4.as_deref(), Some("closed"), "{r:?}");
    assert_eq!(
        (r[4].1.as_str(), r[4].2.as_str(), &r[4].4),
        (me.id.as_str(), "report", &None),
        "{r:?}"
    );
    // 보통 답글로는 닫히지 않는다 — 비운 부름도 `report` 의무다.
    say(&mate, "받음").await;
    assert_eq!(rows(&pool, &root).await[4].4, None);

    // 계획 단계(`planStepId`) — 의무 행의 `plan_step_id` 에 남는다. 다른 스레드에서 본다.
    let plan_root: String = sqlx::query_scalar(
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'plan root', 'user') returning id::text",
    )
    .bind(&channel)
    .bind(&alice.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let step_call = |extra: Value| {
        let mut args = json!({ "channelId": channel, "threadRootId": plan_root, "body": "해 줘", "expect": "report" });
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let (st, who) = (&st, me.clone());
        async move {
            answer_call(st, &who, &args, None, None, false, true, false)
                .await
                .expect("answered")
        }
    };
    let steps = || async {
        sqlx::query_scalar::<_, Option<String>>(
            "select plan_step_id from team_delegation where thread_root_id = $1::uuid order by created_at, id",
        )
        .bind(&plan_root)
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    // 의무 없는 부름에는 실을 수 없다 · 계획이 없으면 거절 — 글도 의무도 없다.
    let stray = call(
        &me,
        json!({ "to": ["ce-mate"], "expect": "none", "planStepId": "s1" }),
    )
    .await;
    assert!(stray.contains("bad_request"), "{stray}");
    let no_plan = step_call(json!({ "to": ["ce-mate"], "planStepId": "s1" })).await;
    assert!(no_plan.contains("no_plan"), "{no_plan}");
    // 계획이 없는 스레드의 부름은 그대로 서고 단계는 비어 있다.
    step_call(json!({ "to": ["ce-mate"] })).await;
    assert_eq!(steps().await, vec![None]);
    sqlx::query(
        "insert into thread_plan(root_id, channel_id, doc) values ($1::uuid, $2::uuid, $3::jsonb)",
    )
    .bind(&plan_root)
    .bind(&channel)
    .bind(json!({ "goal": "g", "groups": [], "steps": [
        { "id": "s1", "title": "one", "state": "active", "assigneeId": mate.id },
        { "id": "s2", "title": "two", "state": "active", "assigneeId": other.id },
        { "id": "s3", "title": "three", "state": "active", "assigneeId": other.id },
    ]}))
    .execute(&pool)
    .await
    .unwrap();
    // 계획에 없는 단계는 거절 — 아무것도 쓰지 않는다.
    let unknown = step_call(json!({ "to": ["ce-mate"], "planStepId": "s9" })).await;
    assert!(unknown.contains("unknown_item"), "{unknown}");
    assert_eq!(steps().await.len(), 1);
    // 적은 단계가 먼저다(담당의 진행 중 단계가 s1 이어도).
    let explicit = step_call(json!({ "to": ["ce-mate"], "planStepId": "s3" })).await;
    assert!(inner(&explicit)["delegationId"].is_string(), "{explicit}");
    // 비우면 담당의 진행 중 단계 하나로 미루어 잡는다.
    step_call(json!({ "to": ["ce-mate"] })).await;
    // 담당의 진행 중 단계가 둘이면 비운다.
    step_call(json!({ "to": ["ce-other"] })).await;
    assert_eq!(
        steps().await,
        vec![None, Some("s3".into()), Some("s1".into()), None]
    );

    // HD4′ — 의무가 걸린 `pending` 단계는 `active` 로 바뀐다. 스위치(`HARKROOM_PLAN_CALL_ACTIVE`)가 꺼져 있으면(기본) 부름은 단계를
    // 건드리지 않는다 — 켰을 때 부르는 길(`activate_called_step`)을 직접 부른다.
    sqlx::query(
        "update thread_plan set doc = jsonb_set(doc, '{steps,1,state}', '\"pending\"') where root_id = $1::uuid",
    )
    .bind(&plan_root)
    .execute(&pool)
    .await
    .unwrap();
    let state = |i: i32| {
        let (pool, plan_root) = (&pool, &plan_root);
        async move {
            sqlx::query_scalar::<_, String>(
                "select doc->'steps'->$2->>'state' from thread_plan where root_id = $1::uuid",
            )
            .bind(plan_root)
            .bind(i)
            .fetch_one(pool)
            .await
            .unwrap()
        }
    };
    let pending = step_call(json!({ "to": ["ce-mate"], "planStepId": "s2" })).await;
    let v = inner(&pending);
    assert!(v.get("planStepActivated").is_none(), "{pending}");
    assert_eq!(state(1).await, "pending");
    let id = v["delegationId"].as_str().unwrap().to_owned();
    let moved = activate_called_step(&st, &me.id, &plan_root, &channel, &id).await;
    assert_eq!(moved.as_ref().map(|(s, _)| s.as_str()), Some("s2"));
    assert_eq!(state(1).await, "active");
    // 이미 진행 중이면 바꿀 것이 없다(판 번호도 그대로) — 다른 단계는 건드리지 않는다.
    assert_eq!(
        activate_called_step(&st, &me.id, &plan_root, &channel, &id).await,
        None
    );
    assert_eq!(
        (state(0).await, state(2).await),
        ("active".into(), "active".into())
    );
    // 단계가 안 걸린 의무는 계획을 쓰지 않는다.
    let loose: String = sqlx::query_scalar(
        "select id::text from team_delegation where thread_root_id = $1::uuid and plan_step_id is null limit 1",
    )
    .bind(&plan_root)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        activate_called_step(&st, &me.id, &plan_root, &channel, &loose).await,
        None
    );
}
