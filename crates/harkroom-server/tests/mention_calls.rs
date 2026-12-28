//! 「누구를 부르나」(`core::mention_calls::resolve`) — 본문 하나가 누구를 부르고 누구를 막는지를 실제 스키마에서 본다: 호출 범위 넷·
//! 꺼진 에이전트, 턴을 깨운 사람(principal)의 권한으로 여는 부름, 팀장·팀원·막힌 팀, 집합·`@channel`, 에이전트 글의 머리 밖 지칭, 토큰·코드.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::core::mention_calls::{Input, Principal, resolve};
use serde_json::{Value, json};
use sqlx::PgPool;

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

async fn human(pool: &PgPool, handle: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role, is_admin) \
         values ($1, $1, 'human', $1, 'member', false) returning id::text",
        &[handle],
    )
    .await
}

async fn agent(pool: &PgPool, handle: &str, scope: &str, owner: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind, role, is_admin) \
         values ($1, $1, 'agent', 'member', false) returning id::text",
        &[handle],
    )
    .await;
    exec(
        pool,
        "insert into agent_config(account_id, invoke_scope, owner_account_id) values ($1::uuid, $2, $3::uuid)",
        &[&id, scope, owner],
    )
    .await;
    id
}

async fn team(pool: &PgPool, name: &str, scope: &str, owner: &str, members: &[&str]) -> String {
    let id = one(
        pool,
        "insert into agent_team(name, created_by, invoke_scope, owner_account_id) \
         values ($1, $3::uuid, $2, $3::uuid) returning id::text",
        &[name, scope, owner],
    )
    .await;
    for m in members {
        exec(
            pool,
            "insert into agent_team_member(team_id, agent_account_id) values ($1::uuid, $2::uuid)",
            &[&id, m],
        )
        .await;
    }
    id
}

fn sorted(v: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut v: Vec<String> = v.into_iter().collect();
    v.sort();
    v
}

/// 사례 하나의 입력과 기대값. 적지 않은 칸은 「없음」이다([`Case::new`]).
struct Case<'a> {
    body: String,
    author: &'a str,
    author_is_agent: bool,
    principal: Option<&'a str>,
    /// 저장되는 본문(이름 → 토큰).
    normalized: String,
    /// 계정으로 처리한 이름.
    handles: Vec<&'a str>,
    called: Vec<&'a str>,
    denied: Vec<&'a str>,
    /// (팀, 받는 사람, 팀장에게만).
    plans: Vec<(&'a str, Vec<&'a str>, bool)>,
    /// `group:<id>`·`team:<id>`.
    targets: Vec<String>,
    channel: bool,
    meta: Value,
}

impl<'a> Case<'a> {
    fn new(body: impl Into<String>, author: &'a str, author_is_agent: bool) -> Self {
        let body = body.into();
        Case {
            normalized: body.clone(),
            body,
            author,
            author_is_agent,
            principal: None,
            handles: vec![],
            called: vec![],
            denied: vec![],
            plans: vec![],
            targets: vec![],
            channel: false,
            meta: json!({}),
        }
    }
}

#[tokio::test]
async fn resolve_decides_who_is_called() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    // h1 은 모든 에이전트의 소유자, h2 는 botl 의 명단에 있고 채널 멤버다(botch 를 부를 수 있다).
    let h1 = &*human(&pool, "mc-h1").await;
    let h2 = &*human(&pool, "mc-h2").await;
    let botc = &*agent(&pool, "mc-botc", "community", h1).await;
    let boto = &*agent(&pool, "mc-boto", "owner", h1).await;
    let botl = &*agent(&pool, "mc-botl", "list", h1).await;
    let botch = &*agent(&pool, "mc-botch", "channel", h1).await;
    let botoff = &*agent(&pool, "mc-botoff", "community", h1).await;
    exec(
        &pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[botoff],
    )
    .await;
    exec(
        &pool,
        "insert into agent_invoker(agent_id, account_id) values ($1::uuid, $2::uuid)",
        &[botl, h2],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility) values ('mc-room', 'standard', 'public') returning id::text",
        &[],
    )
    .await;
    exec(
        &pool,
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[&ch, h2],
    )
    .await;
    let squad = &*team(&pool, "mc-squad", "community", h1, &[botc, boto]).await;
    exec(
        &pool,
        "update agent_team set lead_account_id = $2::uuid where id = $1::uuid",
        &[squad, botc],
    )
    .await;
    let crowd = &*team(
        &pool,
        "mc-crowd",
        "community",
        h1,
        &[botc, boto, botl, botoff],
    )
    .await;
    let locked = &*team(&pool, "mc-locked", "owner", h1, &[botc]).await;
    let crew = one(
        &pool,
        "insert into handle_group(handle, display_name) values ('mc-crew', 'Crew') returning id::text",
        &[],
    )
    .await;

    let cases = [
        // 사람이 부른다 — 범위가 「소유자」인 boto 만 막힌다.
        Case {
            normalized: format!("<@{botc}> <@{boto}> <@{botl}> <@{botch}> hi <@{h1}>"),
            handles: vec!["mc-botc", "mc-botch", "mc-botl", "mc-boto", "mc-h1"],
            called: vec![botc, boto, botl, botch, h1],
            denied: vec![boto],
            meta: json!({ "mentionDenied": ["mc-boto"] }),
            ..Case::new("@mc-botc @mc-boto @mc-botl @mc-botch hi @mc-h1", h2, false)
        },
        // 에이전트가 부르고 턴을 깨운 사람이 없다 — 둘 다 막힌다.
        Case {
            normalized: format!("<@{boto}> <@{botl}> 일"),
            handles: vec!["mc-botl", "mc-boto"],
            called: vec![boto, botl],
            denied: vec![boto, botl],
            meta: json!({ "mentionDenied": ["mc-botl", "mc-boto"], "mentionDeniedPrincipal": "none" }),
            ..Case::new("@mc-boto @mc-botl 일", botc, true)
        },
        // 턴을 깨운 사람이 소유자다 — 그 사람 권한으로 열린다.
        Case {
            principal: Some(h1),
            normalized: format!("<@{boto}> 일"),
            handles: vec!["mc-boto"],
            called: vec![boto],
            meta: json!({ "invokedAsPrincipal": { "principalId": h1, "handles": ["mc-boto"], "ids": [boto] } }),
            ..Case::new("@mc-boto 일", botc, true)
        },
        // 턴을 깨운 사람도 못 부르는 대상은 막힌 채다. 부를 수 있는 것(명단)만 열린다.
        Case {
            principal: Some(h2),
            normalized: format!("<@{boto}> <@{botl}> 일"),
            handles: vec!["mc-botl", "mc-boto"],
            called: vec![boto, botl],
            denied: vec![boto],
            meta: json!({
                "mentionDenied": ["mc-boto"],
                "mentionDeniedPrincipal": "denied",
                "invokedAsPrincipal": { "principalId": h2, "handles": ["mc-botl"], "ids": [botl] },
            }),
            ..Case::new("@mc-boto @mc-botl 일", botc, true)
        },
        // 사람 멘션은 게이트에 걸리지 않는다.
        Case {
            normalized: format!("<@{botl}> <@{h1}> 일"),
            handles: vec!["mc-botl", "mc-h1"],
            called: vec![botl, h1],
            denied: vec![botl],
            meta: json!({ "mentionDenied": ["mc-botl"], "mentionDeniedPrincipal": "none" }),
            ..Case::new("@mc-botl @mc-h1 일", botc, true)
        },
        // 팀장이 있는 팀 — 팀장에게만 간다.
        Case {
            normalized: format!("<@team:{squad}> 해 줘"),
            plans: vec![(squad, vec![botc], true)],
            targets: vec![format!("team:{squad}")],
            ..Case::new("@mc-squad 해 줘", h2, false)
        },
        // 팀장이 없는 팀 — 부를 수 있는 팀원(handle 순)에게. 꺼진 팀원은 빠지고 막힌 팀원은 이름이 남는다.
        Case {
            normalized: format!("<@team:{crowd}> 해 줘"),
            plans: vec![(crowd, vec![botc, botl], false)],
            targets: vec![format!("team:{crowd}")],
            meta: json!({ "mentionDenied": ["mc-boto"] }),
            ..Case::new("@mc-crowd 해 줘", h2, false)
        },
        // 팀 자체의 범위가 막는다.
        Case {
            normalized: format!("<@team:{locked}> 가"),
            targets: vec![format!("team:{locked}")],
            meta: json!({ "mentionDenied": ["mc-locked"] }),
            ..Case::new("@mc-locked 가", h2, false)
        },
        // 에이전트가 불러도 팀 자체의 범위가 막는다 — 턴을 깨운 사람이 그 팀의 소유자여도 그 사람 권한으로 열지 않는다.
        Case {
            normalized: format!("<@team:{locked}> 가"),
            targets: vec![format!("team:{locked}")],
            meta: json!({ "mentionDenied": ["mc-locked"] }),
            ..Case::new("@mc-locked 가", botc, true)
        },
        Case {
            principal: Some(h1),
            normalized: format!("<@team:{locked}> 가"),
            targets: vec![format!("team:{locked}")],
            meta: json!({ "mentionDenied": ["mc-locked"] }),
            ..Case::new("@mc-locked 가", botc, true)
        },
        // 팀과 그 팀장을 함께 부른다.
        Case {
            normalized: format!("<@team:{squad}> <@{botc}> 함께"),
            handles: vec!["mc-botc"],
            called: vec![botc],
            plans: vec![(squad, vec![botc], true)],
            targets: vec![format!("team:{squad}")],
            ..Case::new("@mc-squad @mc-botc 함께", h1, false)
        },
        // 에이전트 글의 머리 밖 멘션은 지칭이다 — 부르지 않는다.
        Case {
            normalized: format!("앞말 <@{boto}> 중간 <@team:{squad}>"),
            handles: vec!["mc-boto"],
            meta: json!({ "mentionRefs": [boto, format!("team:{squad}")] }),
            ..Case::new("앞말 @mc-boto 중간 @mc-squad", botc, true)
        },
        // `@channel` 은 이름 그대로 남고, 집합은 토큰이 된다.
        Case {
            normalized: format!("@channel 공지 <@group:{crew}>"),
            targets: vec![format!("group:{crew}")],
            channel: true,
            ..Case::new("@channel 공지 @mc-crew", h1, false)
        },
        // 에이전트 글의 `@channel` 은 머리에 있을 때만 부름이다.
        Case {
            channel: true,
            ..Case::new("@channel 공지", botc, true)
        },
        Case::new("공지 @channel", botc, true),
        // 저장 토큰으로 적은 부름과 꺼진 에이전트.
        Case {
            normalized: format!("<@{boto}> 토큰으로 부름 <@{botoff}>"),
            handles: vec!["mc-botoff"],
            called: vec![boto, botoff],
            denied: vec![boto, botoff],
            meta: json!({ "mentionDenied": ["mc-boto", "mc-botoff"] }),
            ..Case::new(format!("<@{boto}> 토큰으로 부름 @mc-botoff"), h2, false)
        },
        // 코드 안의 이름과 없는 이름은 멘션이 아니다.
        Case::new("`@mc-botc` 코드 와 @mc-nobody", h1, false),
    ];

    for c in &cases {
        let input = Input {
            body: &c.body,
            channel_id: &ch,
            author_id: c.author,
            author_is_agent: c.author_is_agent,
            reply_grant_thread_id: None,
            principal: c.principal.map(|id| Principal { id }),
            now_ms: 0,
        };
        let mut conn = pool.acquire().await.unwrap();
        let r = resolve(&mut conn, &input).await.unwrap();
        let name = format!("{} (principal {:?})", c.body, c.principal);
        let strings = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(r.normalized_body, c.normalized, "{name}: 저장 본문");
        assert_eq!(
            sorted(r.account_handles),
            sorted(strings(&c.handles)),
            "{name}: 계정 이름"
        );
        assert_eq!(r.called_ids, strings(&c.called), "{name}: 부른 계정");
        assert_eq!(
            sorted(r.denied_ids),
            sorted(strings(&c.denied)),
            "{name}: 막힌 계정"
        );
        let plans: Vec<_> = r
            .team_plans
            .iter()
            .map(|p| (p.team_id.clone(), p.recipients.clone(), p.via_lead))
            .collect();
        let want: Vec<_> = c
            .plans
            .iter()
            .map(|(t, to, lead)| (t.to_string(), strings(to), *lead))
            .collect();
        assert_eq!(plans, want, "{name}: 팀 부름");
        let targets: Vec<_> = r
            .target_call
            .iter()
            .map(|t| format!("{}:{}", t.kind.as_str(), t.id))
            .collect();
        assert_eq!(targets, c.targets, "{name}: 집합·팀");
        assert_eq!(r.channel_called, c.channel, "{name}: @channel");
        // 막힌 이름의 순서는 약속이 아니다(계정 조회에 순서가 없다).
        let mut meta = Value::Object(r.call_meta);
        if let Some(names) = meta.get_mut("mentionDenied").and_then(Value::as_array_mut) {
            names.sort_by_key(|v| v.as_str().map(str::to_string));
        }
        let mut want = c.meta.clone();
        if let Some(names) = want.get_mut("mentionDenied").and_then(Value::as_array_mut) {
            names.sort_by_key(|v| v.as_str().map(str::to_string));
        }
        assert_eq!(meta, want, "{name}: 글 meta");
    }
}
