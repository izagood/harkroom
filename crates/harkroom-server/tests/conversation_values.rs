//! 대화 화면이 읽는 값 — DM 마지막 글·스레드 제목·작업 기록 시각을 실제 Postgres 와 HTTP 핸들러로 본다.
//! 볼 수 없는 채널의 제목·글이 나가지 않는 것이 이 파일의 핵심이다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use axum::extract::{Path, RawQuery, State};
use harkroom_server::auth::{Account, RequireAccount};
use harkroom_server::core::{agent_wakes_read, channels, msg_list, msg_read};
use harkroom_server::directory;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn mk(pool: &PgPool, handle: &str, kind: &str) -> Account {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, login_id) \
         values ($1, $1, $2, case when $2 = 'human' then $1 end) returning id::text",
        &[handle, kind],
    )
    .await;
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

async fn chan(pool: &PgPool, name: &str, kind: &str, vis: &str, members: &[&Account]) -> String {
    let id = one(
        pool,
        "insert into channel(name, kind, visibility) values ($1, $2, $3) returning id::text",
        &[name, kind, vis],
    )
    .await;
    for m in members {
        one(pool, "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid) returning account_id::text", &[&id, &m.id]).await;
    }
    id
}

/// 글 하나. `root` 가 빈 글자면 머리 글.
async fn post(
    pool: &PgPool,
    ch: &str,
    by: &Account,
    root: &str,
    kind: &str,
    lane: &str,
    body: &str,
) -> String {
    one(
        pool,
        "insert into message(channel_id, author_id, thread_root_id, kind, lane, body, created_at) \
         values ($1::uuid, $2::uuid, nullif($3, '')::uuid, $4, $5, $6, clock_timestamp()) returning id::text",
        &[ch, &by.id, root, kind, lane, body],
    )
    .await
}

async fn title(pool: &PgPool, root: &str, t: &str) {
    one(pool, "insert into thread_title(thread_root_id, agent_title) values ($1::uuid, $2) returning agent_title", &[root, t]).await;
}

async fn wake(pool: &PgPool, agent: &Account, ch: &str, root: &str) {
    let m = post(pool, ch, agent, root, "wake", "work", "다시 본다").await;
    one(pool, "insert into agent_wake(account_id, channel_id, message_id, wake_at) values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour') returning id::text", &[&agent.id, ch, &m]).await;
}

async fn body(r: axum::response::Response) -> (u16, Value) {
    let s = r.status().as_u16();
    let b = axum::body::to_bytes(r.into_body(), usize::MAX)
        .await
        .unwrap();
    (s, serde_json::from_slice(&b).unwrap())
}

fn auth(a: &Account) -> RequireAccount {
    RequireAccount(a.clone(), harkroom_server::auth::Auth::default())
}

struct Fx {
    pool: PgPool,
    tag: String,
    me: Account,
    other: Account,
    bot: Account,
}

async fn fx() -> Option<Fx> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let tag = format!(
        "{:09}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos()
    );
    let me = mk(&pool, &format!("cv_me_{tag}"), "human").await;
    let other = mk(&pool, &format!("cv_ot_{tag}"), "human").await;
    let bot = mk(&pool, &format!("cv_bot_{tag}"), "agent").await;
    Some(Fx {
        pool,
        tag,
        me,
        other,
        bot,
    })
}

#[tokio::test]
async fn dms_carry_the_last_live_message_of_my_dms_only() {
    let Some(f) = fx().await else { return };
    let mine = chan(
        &f.pool,
        &format!("d1{}", f.tag),
        "dm",
        "private",
        &[&f.me, &f.other],
    )
    .await;
    let empty = chan(
        &f.pool,
        &format!("d2{}", f.tag),
        "dm",
        "private",
        &[&f.me, &f.bot],
    )
    .await;
    let theirs = chan(
        &f.pool,
        &format!("d3{}", f.tag),
        "dm",
        "private",
        &[&f.other, &f.bot],
    )
    .await;
    post(&f.pool, &mine, &f.me, "", "user", "human", "먼저").await;
    let last = post(
        &f.pool,
        &mine,
        &f.other,
        "",
        "user",
        "human",
        &"가".repeat(400),
    )
    .await;
    let gone = post(&f.pool, &mine, &f.other, "", "user", "human", "지운 비밀").await;
    one(
        &f.pool,
        "update message set deleted_at = now() where id = $1::uuid returning id::text",
        &[&gone],
    )
    .await;
    post(&f.pool, &theirs, &f.other, "", "user", "human", "남의 비밀").await;
    let (s, v) = body(directory::dms(State(f.pool.clone()), auth(&f.me)).await).await;
    assert_eq!(s, 200);
    let dms = v["dms"].as_array().unwrap();
    assert_eq!(dms.len(), 2, "{v}");
    assert!(!v.to_string().contains("비밀"), "{v}");
    let d = &dms[0];
    assert_eq!(d["id"], json!(mine));
    assert_eq!(d["lastMessage"]["id"], json!(last));
    assert_eq!(d["lastMessage"]["authorId"], json!(f.other.id));
    assert_eq!(
        d["lastMessage"]["text"].as_str().unwrap().chars().count(),
        300
    );
    let at = one(
        &f.pool,
        "select created_at::text from message where id = $1::uuid",
        &[&last],
    )
    .await;
    assert_eq!(d["lastMessageAt"], json!(at), "시각과 앞부분이 같은 글이다");
    assert_eq!(dms[1]["id"], json!(empty));
    assert!(dms[1]["lastMessage"].is_null() && dms[1]["lastMessageAt"].is_null());
}

#[tokio::test]
async fn thread_titles_never_leave_channels_the_viewer_cannot_see() {
    let Some(f) = fx().await else { return };
    let open = chan(
        &f.pool,
        &format!("o{}", f.tag),
        "standard",
        "public",
        &[&f.bot],
    )
    .await;
    let shut = chan(
        &f.pool,
        &format!("s{}", f.tag),
        "standard",
        "private",
        &[&f.bot, &f.other],
    )
    .await;
    let (r1, r2) = (
        post(&f.pool, &open, &f.bot, "", "user", "human", "머리").await,
        post(&f.pool, &shut, &f.bot, "", "user", "human", "머리").await,
    );
    title(&f.pool, &r1, "열린 제목").await;
    title(&f.pool, &r2, "비공개 제목").await;
    wake(&f.pool, &f.bot, &open, &r1).await;
    wake(&f.pool, &f.bot, &shut, &r2).await;
    // 소유한 에이전트의 예약은 볼 수 없는 채널 것도 줄은 온다 — 제목만 가린다.
    one(&f.pool, "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid) \
         on conflict (account_id) do update set owner_account_id = excluded.owner_account_id returning account_id::text", &[&f.bot.id, &f.me.id]).await;
    let pool = Arc::new(f.pool.clone());
    let mut admin = f.me.clone();
    admin.is_admin = true;
    for (who, q) in [
        (&f.me, None),
        (&admin, None),
        (&f.me, Some("scope=visible".to_string())),
    ] {
        let (s, v) =
            body(agent_wakes_read::agent_wakes(State(pool.clone()), auth(who), RawQuery(q)).await)
                .await;
        assert_eq!(s, 200);
        let of = |root: &str| {
            v["wakes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|w| w["threadRootId"] == root)
                .cloned()
        };
        assert_eq!(
            of(&r1).unwrap()["threadTitle"],
            json!({ "agent": "열린 제목", "manual": null })
        );
        if let Some(w) = of(&r2) {
            assert!(w["threadTitle"].is_null(), "{w}");
        }
        assert!(!v.to_string().contains("비공개 제목"), "{v}");
    }
    // 글 하나 읽기.
    let (s, v) =
        body(msg_read::get_message(State(pool.clone()), auth(&f.me), Path(r1.clone())).await).await;
    assert_eq!((s, &v["threadTitle"]["agent"]), (200, &json!("열린 제목")));
    let (s, v) =
        body(msg_read::get_message(State(pool.clone()), auth(&f.me), Path(r2.clone())).await).await;
    assert_eq!(s, 403);
    assert!(!v.to_string().contains("비공개 제목"));
    // 예약 글 목록 — 다른 채널의 머리를 가리켜도 그 제목은 싣지 않는다.
    for root in [&r1, &r2] {
        one(&f.pool, "insert into scheduled_message(channel_id, author_id, thread_root_id, body, send_at) \
             values ($1::uuid, $2::uuid, $3::uuid, 'x', now() + interval '1 hour') returning id::text", &[&open, &f.me.id, root]).await;
    }
    let (s, v) = body(channels::scheduled(State(pool), auth(&f.me), Path(open)).await).await;
    assert_eq!(s, 200);
    let of = |root: &str| {
        v["scheduled"]
            .as_array()
            .unwrap()
            .iter()
            .find(|w| w["threadRootId"] == root)
            .unwrap()
            .clone()
    };
    assert_eq!(of(&r1)["threadTitle"]["agent"], json!("열린 제목"));
    assert!(of(&r2)["threadTitle"].is_null());
}

#[tokio::test]
async fn wake_list_drops_the_title_when_the_first_message_is_deleted() {
    let Some(f) = fx().await else { return };
    let ch = chan(
        &f.pool,
        &format!("d{}", f.tag),
        "standard",
        "public",
        &[&f.bot],
    )
    .await;
    let kept = post(&f.pool, &ch, &f.bot, "", "user", "human", "머리").await;
    let gone = post(&f.pool, &ch, &f.bot, "", "user", "human", "머리").await;
    title(&f.pool, &kept, "남은 제목").await;
    title(&f.pool, &gone, "지운 제목").await;
    // 사람이 붙인 제목도 같이 가린다.
    one(
        &f.pool,
        "update thread_title set manual_title = '지운 손 제목' where thread_root_id = $1::uuid returning manual_title",
        &[&gone],
    )
    .await;
    wake(&f.pool, &f.bot, &ch, &kept).await;
    wake(&f.pool, &f.bot, &ch, &gone).await;
    one(
        &f.pool,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid) returning account_id::text",
        &[&f.bot.id, &f.me.id],
    )
    .await;
    let admin = Account {
        is_admin: true,
        ..f.other.clone()
    };
    let pool = Arc::new(f.pool.clone());
    // (보는 사람, 질의) — 소유자·관리자·보이는 채널 세 범위.
    let scopes = [
        (&f.me, None),
        (&admin, None),
        (&f.me, Some("scope=visible".to_string())),
    ];
    for deleted in [false, true] {
        if deleted {
            one(
                &f.pool,
                "update message set deleted_at = now() where id = $1::uuid returning id::text",
                &[&gone],
            )
            .await;
        }
        for (who, q) in scopes.clone() {
            let (s, v) = body(
                agent_wakes_read::agent_wakes(State(pool.clone()), auth(who), RawQuery(q)).await,
            )
            .await;
            assert_eq!(s, 200);
            let of = |root: &str| {
                v["wakes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|w| w["threadRootId"] == root)
                    .unwrap()
                    .clone()
            };
            assert_eq!(
                of(&kept)["threadTitle"],
                json!({ "agent": "남은 제목", "manual": null })
            );
            // 줄과 사유는 남고 제목만 빠진다.
            assert_eq!(of(&gone)["reason"], "다시 본다");
            let want = if deleted {
                Value::Null
            } else {
                json!({ "agent": "지운 제목", "manual": "지운 손 제목" })
            };
            assert_eq!(of(&gone)["threadTitle"], want, "deleted={deleted}");
        }
    }
}

#[tokio::test]
async fn work_log_times_match_the_lines_reply_count_leaves_out() {
    let Some(f) = fx().await else { return };
    let ch = chan(
        &f.pool,
        &format!("w{}", f.tag),
        "standard",
        "public",
        &[&f.me, &f.bot],
    )
    .await;
    let root = post(&f.pool, &ch, &f.me, "", "user", "human", "일").await;
    let quiet = post(&f.pool, &ch, &f.me, "", "user", "human", "사람만").await;
    post(&f.pool, &ch, &f.me, &quiet, "user", "human", "답").await;
    post(&f.pool, &ch, &f.me, &root, "user", "human", "사람 답").await;
    let first = post(&f.pool, &ch, &f.bot, &root, "progress", "work", "시작").await;
    let last = post(&f.pool, &ch, &f.bot, &root, "user", "work", "작업 글").await;
    post(&f.pool, &ch, &f.bot, &root, "user", "human", "끝").await;
    let gone = post(&f.pool, &ch, &f.bot, &root, "progress", "work", "지움").await;
    one(
        &f.pool,
        "update message set deleted_at = now() where id = $1::uuid returning id::text",
        &[&gone],
    )
    .await;
    let rows: Vec<Value> = msg_list::latest_rest_rows(&f.pool, &ch)
        .await
        .unwrap()
        .iter()
        .map(|r| serde_json::from_str(r).unwrap())
        .collect();
    let of = |id: &str| rows.iter().find(|r| r["id"] == id).unwrap();
    let iso = "select to_char(created_at at time zone 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.MS\"Z\"') from message where id = $1::uuid";
    assert_eq!(
        of(&root)["activityCount"].as_i64().unwrap() - of(&root)["replyCount"].as_i64().unwrap(),
        2
    );
    assert_eq!(
        of(&root)["workLog"],
        json!({ "firstAt": one(&f.pool, iso, &[&first]).await, "lastAt": one(&f.pool, iso, &[&last]).await })
    );
    assert!(of(&quiet).get("workLog").is_none());
}
