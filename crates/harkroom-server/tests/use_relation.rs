//! 관계 함수(마이그레이션 275 `agent_use_relation`·`agent_use_items`)를 실제 스키마에서 본다: 소유자·대리·없음 · 사람 줄이 먼저 ·
//! 나머지는 가장 높은 단계 · 채널 한정 줄이 같은 대상의 전체 줄을 가림 · 만료된 줄은 「없음」으로 자리를 지킴 · 거둔 줄은 빠짐 ·
//! 지우거나 끈 계정 · 묶음에 든 에이전트 · 항목은 지금 가진 것과 교집합이고 꼴이 어긋나면 없음 ·
//! 허용 줄이 없을 때 게이트의 답이 바꾸기 전과 같은가 · 꺼진 계정의 부름 · 기동 때의 권한 확인.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::invoke_gate::{
    AgentFacts, Ctx, Via, invoke_facts, is_eligible_delegate, may_invoke,
};
use harkroom_server::core::use_relation::{Relation, missing, relation};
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
        "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text",
        &[handle],
    )
    .await
}

async fn agent(pool: &PgPool, handle: &str, scope: &str, owner: &str, trust: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
        &[handle],
    )
    .await;
    exec(
        pool,
        "insert into agent_config(account_id, invoke_scope, owner_account_id, trust_siblings) values ($1::uuid, $2, $3::uuid, $4::bool)",
        &[&id, scope, owner, trust],
    )
    .await;
    id
}

async fn channel(pool: &PgPool, name: &str, kind: &str, by: &str) -> String {
    one(
        pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, $2, 'private', $3::uuid) returning id::text",
        &[name, kind, by],
    )
    .await
}

async fn join(pool: &PgPool, ch: &str, who: &str) {
    exec(
        pool,
        "insert into channel_member(channel_id, account_id) values ($1::uuid, $2::uuid)",
        &[ch, who],
    )
    .await;
}

async fn ask(pool: &PgPool, agent: &str, who: &str, ch: Option<&str>) -> Relation {
    let mut c = pool.acquire().await.unwrap();
    relation(&mut c, agent, who, ch).await.unwrap()
}

fn none_items() -> Value {
    json!({"secrets": [], "apis": [], "memory": false, "mcp": []})
}

/// (관계, 단계, 까닭, 줄 id).
async fn short(
    pool: &PgPool,
    agent: &str,
    who: &str,
    ch: Option<&str>,
) -> (String, i16, String, Option<String>) {
    let r = ask(pool, agent, who, ch).await;
    if r.relation == "none" {
        assert_eq!(r.items, Some(none_items()));
    }
    (r.relation, r.stage, r.reason, r.grant_id)
}

fn is(
    rel: &str,
    stage: i16,
    reason: &str,
    id: Option<&str>,
) -> (String, i16, String, Option<String>) {
    (rel.into(), stage, reason.into(), id.map(str::to_owned))
}

struct Grants<'a> {
    pool: &'a PgPool,
    agent: &'a str,
}

impl Grants<'_> {
    /// 대상 id·채널이 빈 글자면 null.
    async fn give(
        &self,
        kind: &str,
        subject: &str,
        ch: &str,
        stage: &str,
        expired: bool,
    ) -> String {
        one(
            self.pool,
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, channel_id, stage, expires_at) \
             values ($1::uuid, $2, nullif($3, '')::uuid, nullif($4, '')::uuid, $5::smallint, \
                     case when $6 = 'y' then now() - interval '1 minute' end) returning id::text",
            &[self.agent, kind, subject, ch, stage, if expired { "y" } else { "n" }],
        )
        .await
    }
    async fn clear(&self) {
        exec(
            self.pool,
            "update agent_use_grant set revoked_at = now() where agent_id = $1::uuid and revoked_at is null",
            &[self.agent],
        )
        .await;
    }
}

async fn pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(PgPool::connect(&url).await.unwrap())
}

#[tokio::test]
async fn grant_lines_pick_one_winner() {
    let Some(pool) = pool().await else { return };
    let owner = human(&pool, "ur-owner").await;
    let bob = human(&pool, "ur-bob").await;
    let eve = human(&pool, "ur-eve").await;
    let a = agent(&pool, "ur-agent", "owner", &owner, "false").await;
    let ch = channel(&pool, "ur-one", "standard", &owner).await;
    let other = channel(&pool, "ur-two", "standard", &owner).await;
    join(&pool, &ch, &bob).await;
    const GROUP: &str =
        "insert into handle_group(handle, display_name) values ($1, $1) returning id::text";
    let g1 = one(&pool, GROUP, &["ur-g1"]).await;
    let g2 = one(&pool, GROUP, &["ur-g2"]).await;
    for g in [&g1, &g2] {
        exec(
            &pool,
            "insert into handle_group_member(group_id, account_id) values ($1::uuid, $2::uuid)",
            &[g, &bob],
        )
        .await;
    }
    let c = Some(ch.as_str());
    let g = Grants {
        pool: &pool,
        agent: &a,
    };

    // 줄이 없으면 없음. 소유자는 줄과 무관하다.
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("none", 0, "no_row", None)
    );
    let me = ask(&pool, &a, &owner, None).await;
    assert_eq!((me.relation.as_str(), me.stage), ("owner", 3));
    assert_eq!(me.items, None);

    // 사람이 아닌 줄끼리는 가장 높은 단계.
    let any = g.give("anyone", "", "", "1", false).await;
    assert_eq!(
        short(&pool, &a, &eve, None).await,
        is("allowed", 1, "anyone", Some(&any))
    );
    let l2 = g.give("group", &g1, "", "2", false).await;
    let l3 = g.give("group", &g2, "", "3", false).await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("allowed", 3, "group", Some(&l3))
    );
    // 사람 줄이 있으면 단계가 낮아도 그것이 답이다.
    let p1 = g.give("person", &bob, "", "1", false).await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("allowed", 1, "person", Some(&p1))
    );
    // 채널 한정 사람 줄은 그 채널에서만 전체 사람 줄을 가린다.
    let p2 = g.give("person", &bob, &ch, "2", false).await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("allowed", 2, "person", Some(&p2))
    );
    assert_eq!(
        short(&pool, &a, &bob, Some(&other)).await,
        is("allowed", 1, "person", Some(&p1))
    );
    assert_eq!(
        short(&pool, &a, &bob, None).await,
        is("allowed", 1, "person", Some(&p1))
    );
    // 만료된 채널 한정 줄: 그 채널에서만 없음.
    exec(
        &pool,
        "update agent_use_grant set expires_at = now() - interval '1 second' where id = $1::uuid",
        &[&p2],
    )
    .await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("none", 0, "expired", Some(&p2))
    );
    assert_eq!(
        short(&pool, &a, &bob, Some(&other)).await,
        is("allowed", 1, "person", Some(&p1))
    );
    // 만료된 전체 사람 줄: 묶음이 몇 단계든 없음.
    exec(
        &pool,
        "update agent_use_grant set expires_at = now() where id = $1::uuid",
        &[&p1],
    )
    .await;
    assert_eq!(
        short(&pool, &a, &bob, Some(&other)).await,
        is("none", 0, "expired", Some(&p1))
    );
    // 아직 안 지난 만료는 그대로 산다.
    exec(
        &pool,
        "update agent_use_grant set expires_at = now() + interval '1 hour' where id = $1::uuid",
        &[&p1],
    )
    .await;
    assert_eq!(
        short(&pool, &a, &bob, Some(&other)).await,
        is("allowed", 1, "person", Some(&p1))
    );
    // 거두면 빠지고 묶음 단계가 답이다.
    exec(&pool, "update agent_use_grant set revoked_at = now() where subject_kind = 'person' and agent_id = $1::uuid", &[&a]).await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("allowed", 3, "group", Some(&l3))
    );

    // 만료된 묶음 줄: 그 묶음만 없음이고 다른 줄은 그대로 센다.
    exec(
        &pool,
        "update agent_use_grant set expires_at = now() where id = $1::uuid",
        &[&l3],
    )
    .await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("allowed", 2, "group", Some(&l2))
    );
    // 만료된 채널 한정 묶음 줄은 같은 묶음의 전체 줄을 가린다. 남는 것은 누구나 줄.
    let l2c = g.give("group", &g1, &ch, "2", true).await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("allowed", 1, "anyone", Some(&any))
    );
    assert_eq!(
        short(&pool, &a, &bob, Some(&other)).await,
        is("allowed", 2, "group", Some(&l2))
    );
    // 모두 만료면 없음 — 채널 한정 줄을 까닭으로 준다.
    exec(
        &pool,
        "update agent_use_grant set expires_at = now() where id = $1::uuid",
        &[&any],
    )
    .await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("none", 0, "expired", Some(&l2c))
    );
    // 단계가 같으면 채널 한정 줄.
    g.clear().await;
    g.give("group", &g1, "", "2", false).await;
    let same = g.give("group", &g2, &ch, "2", false).await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("allowed", 2, "group", Some(&same))
    );

    // 묶음에서 나가면 바로 안 맞는다.
    exec(
        &pool,
        "delete from handle_group_member where account_id = $1::uuid",
        &[&bob],
    )
    .await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("none", 0, "no_row", None)
    );
    // 채널 멤버 줄: 부른 채널의 멤버만, DM·채널 없는 부름은 아니다.
    let m = g.give("channel_members", "", "", "1", false).await;
    let dm = channel(&pool, "ur-dm", "dm", &owner).await;
    join(&pool, &dm, &bob).await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("allowed", 1, "channel_members", Some(&m))
    );
    for (who, at) in [
        (&bob, Some(other.as_str())),
        (&bob, Some(dm.as_str())),
        (&bob, None),
        (&eve, c),
    ] {
        assert_eq!(
            short(&pool, &a, who, at).await,
            is("none", 0, "no_row", None)
        );
    }

    // 끄거나 지운 계정 — 시킨 쪽도 에이전트도, 소유자여도.
    g.clear().await;
    g.give("anyone", "", "", "1", false).await;
    for (set, unset) in [
        (
            "update account set disabled_at = now() where id = $1::uuid",
            "update account set disabled_at = null where id = $1::uuid",
        ),
        (
            "update account set deleted_at = now() where id = $1::uuid",
            "update account set deleted_at = null where id = $1::uuid",
        ),
    ] {
        for who in [&bob, &owner] {
            exec(&pool, set, &[who]).await;
            assert_eq!(
                short(&pool, &a, who, c).await,
                is("none", 0, "caller_off", None)
            );
            exec(&pool, unset, &[who]).await;
        }
        exec(&pool, set, &[&a]).await;
        for who in [&bob, &owner] {
            assert_eq!(
                short(&pool, &a, who, c).await,
                is("none", 0, "agent_off", None)
            );
        }
        exec(&pool, unset, &[&a]).await;
    }
    // 없는 id·사람을 에이전트 자리에 둔 물음도 한 줄로 답한다.
    let nobody = "00000000-0000-4000-8000-000000000000";
    assert_eq!(
        short(&pool, &a, nobody, c).await,
        is("none", 0, "caller_off", None)
    );
    assert_eq!(
        short(&pool, &bob, &owner, c).await,
        is("none", 0, "agent_off", None)
    );

    // 허용 줄은 사람에게만 — 묶음·채널에 든 에이전트에게는 안 맞는다.
    let bot = agent(&pool, "ur-bot", "owner", &eve, "true").await;
    join(&pool, &ch, &bot).await;
    exec(
        &pool,
        "insert into handle_group_member(group_id, account_id) values ($1::uuid, $2::uuid)",
        &[&g1, &bot],
    )
    .await;
    g.give("group", &g1, "", "3", false).await;
    g.give("person", &bot, "", "3", false).await;
    assert_eq!(
        short(&pool, &a, &bot, c).await,
        is("none", 0, "no_row", None)
    );
    // 대리는 같은 소유자의 owner 에이전트이고 명단에 있을 때.
    let sib = agent(&pool, "ur-sib", "owner", &owner, "false").await;
    assert_eq!(
        short(&pool, &a, &sib, c).await,
        is("none", 0, "no_row", None)
    );
    exec(
        &pool,
        "insert into agent_owner_delegate(agent_id, delegate_id) values ($1::uuid, $2::uuid)",
        &[&a, &sib],
    )
    .await;
    assert_eq!(
        short(&pool, &a, &sib, c).await,
        is("delegate", 3, "delegate", None)
    );

    // 옛 범위는 맞는 허용 줄이 하나도 없을 때만 읽는다 — 만료된 줄이 있으면 「없음」이다.
    g.clear().await;
    exec(
        &pool,
        "update agent_config set invoke_scope = 'community' where account_id = $1::uuid",
        &[&a],
    )
    .await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("allowed", 1, "legacy_scope", None)
    );
    assert_eq!(ask(&pool, &a, &bob, c).await.items, Some(none_items()));
    let gone = g.give("person", &bob, "", "2", true).await;
    assert_eq!(
        short(&pool, &a, &bob, c).await,
        is("none", 0, "expired", Some(&gone))
    );
}

#[tokio::test]
async fn items_are_what_the_agent_still_has() {
    let Some(pool) = pool().await else { return };
    let owner = human(&pool, "ui-owner").await;
    let bob = human(&pool, "ui-bob").await;
    let a = agent(&pool, "ui-agent", "owner", &owner, "false").await;
    let mut secrets = vec![];
    for n in ["ui-s1", "ui-s2", "ui-s3"] {
        secrets.push(
            one(
                &pool,
                "insert into secret(name, kind, owner_account_id) values ($1, 'text', $2::uuid) returning id::text",
                &[n, &owner],
            )
            .await,
        );
    }
    let mut apis = vec![];
    for n in ["ui-a1", "ui-a2", "ui-a3"] {
        apis.push(
            one(
                &pool,
                "insert into api_connector(name, owner_account_id, base_url, auth_kind, methods) \
                 values ($1, $2::uuid, 'https://api.example.com', 'none', array['GET']) returning id::text",
                &[n, &owner],
            )
            .await,
        );
    }
    // 첫째는 살아 있는 부여, 둘째는 멈춘 부여, 셋째는 부여 없음.
    for (i, sus) in [(0, "n"), (1, "y")] {
        exec(
            &pool,
            "insert into secret_grant(secret_id, agent_id, granted_by, suspended_at) values ($1::uuid, $2::uuid, $3::uuid, case when $4 = 'y' then now() end)",
            &[&secrets[i], &a, &owner, sus],
        )
        .await;
        exec(
            &pool,
            "insert into account_grant(account_id, capability, scope, granted_by, suspended_at) \
             values ($2::uuid, 'api.call', 'connector:' || $1, $3::uuid, case when $4 = 'y' then now() end)",
            &[&apis[i], &a, &owner, sus],
        )
        .await;
    }
    for n in ["ui-on", "ui-off"] {
        exec(
            &pool,
            "insert into mcp_server(name, credential_kind) values ($1, 'community')",
            &[n],
        )
        .await;
    }
    exec(
        &pool,
        "insert into agent_mcp_server(agent_id, name) values ($1::uuid, 'ui-on')",
        &[&a],
    )
    .await;
    exec(
        &pool,
        "insert into agent_use_grant(agent_id, subject_kind, subject_id, stage, secret_ids, api_connector_ids, memory, mcp_servers) \
         values ($1::uuid, 'person', $2::uuid, 2, string_to_array($3, ',')::uuid[], string_to_array($4, ',')::uuid[], true, array['ui-off', 'ui-on', 'ui-none'])",
        &[&a, &bob, &secrets.join(","), &apis.join(",")],
    )
    .await;
    let want =
        json!({"secrets": [secrets[0]], "apis": [apis[0]], "memory": true, "mcp": ["ui-on"]});
    assert_eq!(ask(&pool, &a, &bob, None).await.items, Some(want.clone()));

    let items = async |v: &str| -> Value {
        let s = one(
            &pool,
            "select agent_use_items($1::uuid, $2::jsonb)::text",
            &[&a, v],
        )
        .await;
        serde_json::from_str(&s).unwrap()
    };
    let full =
        json!({"secrets": secrets, "apis": apis, "memory": true, "mcp": ["ui-on", "ui-off"]});
    assert_eq!(items(&full.to_string()).await, want);
    // 꼴이 어긋나면 통째로 항목 없음이다 — 맞는 열쇠만 골라 살리지 않는다.
    let bad = |k: &str, v: Value| {
        let mut o = full.clone();
        o[k] = v;
        o
    };
    let mut short_one = full.clone();
    short_one.as_object_mut().unwrap().remove("mcp");
    for v in [
        json!({}),
        json!(null),
        json!([]),
        json!("x"),
        short_one,
        bad("extra", json!(1)),
        bad("secrets", json!(null)),
        bad("secrets", json!([1])),
        bad("secrets", json!([[secrets[0]]])),
        bad("apis", json!({"a": 1})),
        bad("memory", json!("true")),
        bad("memory", json!(null)),
        bad("mcp", json!("ui-on")),
        bad("mcp", json!(["ui-on", null])),
    ] {
        assert_eq!(items(&v.to_string()).await, none_items(), "{v}");
    }
    let null: String = sqlx::query_scalar("select agent_use_items($1::uuid, null)::text")
        .bind(&a)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&null).unwrap(), none_items());
    // 부여가 만료되거나 서버를 떼면 다음 물음부터 빠진다.
    exec(
        &pool,
        "update account_grant set expires_at = now() where account_id = $1::uuid",
        &[&a],
    )
    .await;
    exec(
        &pool,
        "delete from agent_mcp_server where agent_id = $1::uuid",
        &[&a],
    )
    .await;
    assert_eq!(
        ask(&pool, &a, &bob, None).await.items,
        Some(json!({"secrets": [secrets[0]], "apis": [], "memory": true, "mcp": []}))
    );
}

/// 관계 함수로 바꾸기 전 게이트의 답(범위·대리 — 회신권 앞까지). 새 게이트와 견주려고 옛 문장을 여기에 남긴다.
async fn old_answer(pool: &PgPool, f: &AgentFacts, who: &str, ch: &str) -> bool {
    let has = async |sql: &'static str, a: &str| one(pool, sql, &[a, who]).await == "y";
    match f.invoke_scope.as_str() {
        "community" => true,
        "owner" => {
            f.owner_account_id.as_deref() == Some(who)
                || is_eligible_delegate(
                    &mut pool.acquire().await.unwrap(),
                    &f.agent_id,
                    f.owner_account_id.as_deref(),
                    who,
                    true,
                )
                .await
                .unwrap()
        }
        "list" => {
            has(
                "select case when exists (select 1 from agent_invoker where agent_id = $1::uuid and account_id = $2::uuid) then 'y' else 'n' end",
                &f.agent_id,
            )
            .await
        }
        "channel" => {
            !ch.is_empty()
                && has(
                    "select case when exists (select 1 from channel_member m join channel c on c.id = m.channel_id \
                       where m.channel_id = $1::uuid and m.account_id = $2::uuid and c.kind <> 'dm') then 'y' else 'n' end",
                    ch,
                )
                .await
        }
        _ => false,
    }
}

async fn gate(pool: &PgPool, f: &AgentFacts, who: &str, ch: &str, via: Via) -> bool {
    gate_in(pool, f, who, ch, via, None).await
}

async fn gate_in(
    pool: &PgPool,
    f: &AgentFacts,
    who: &str,
    ch: &str,
    via: Via,
    thread: Option<&str>,
) -> bool {
    let ctx = Ctx {
        caller_id: who,
        channel_id: ch,
        via,
        reply_grant_thread_id: thread,
    };
    may_invoke(&mut pool.acquire().await.unwrap(), f, &ctx)
        .await
        .unwrap()
}

/// 허용 줄이 없으면 부를 수 있는 사람은 바꾸기 전과 같다. 다른 것은 꺼지거나 지워진 계정이 부를 때(거절)뿐이다.
#[tokio::test]
async fn without_lines_the_gate_answers_as_before() {
    let Some(pool) = pool().await else { return };
    let owner = human(&pool, "ug-owner").await;
    let bob = human(&pool, "ug-bob").await;
    let eve = human(&pool, "ug-eve").await;
    let ch = channel(&pool, "ug-ch", "standard", &owner).await;
    let dm = channel(&pool, "ug-dm", "dm", &owner).await;
    // 소유자가 든 채널 — 채널 범위 에이전트의 소유자가 부를 수 있는 곳은 여기뿐이다.
    let own = channel(&pool, "ug-own", "standard", &owner).await;
    for c in [&ch, &dm] {
        join(&pool, c, &bob).await;
    }
    join(&pool, &own, &owner).await;
    const LISTED: &str =
        "insert into agent_invoker(agent_id, account_id) values ($1::uuid, $2::uuid)";
    let mut agents = vec![];
    for (i, scope) in ["community", "owner", "list", "channel"].iter().enumerate() {
        for trust in ["true", "false"] {
            let id = agent(&pool, &format!("ug-a{i}-{trust}"), scope, &owner, trust).await;
            if *scope == "list" {
                exec(&pool, LISTED, &[&id, &bob]).await;
            }
            agents.push(id);
        }
    }
    // 소유자가 자기 명단에 든 에이전트.
    let listed = agent(&pool, "ug-listed", "list", &owner, "false").await;
    exec(&pool, LISTED, &[&listed, &owner]).await;
    agents.push(listed.clone());
    let bare = one(&pool, "insert into account(handle, display_name, kind) values ('ug-bare', 'x', 'agent') returning id::text", &[]).await;
    agents.push(bare.clone());
    let stranger = agent(&pool, "ug-stranger", "owner", &eve, "true").await;
    let mut callers = agents.clone();
    callers.extend([owner.clone(), bob.clone(), eve.clone(), stranger]);
    let facts = invoke_facts(&mut pool.acquire().await.unwrap(), &agents)
        .await
        .unwrap();
    let (mut allowed, mut refused, mut kept) = (0, 0, 0);
    for a in &agents {
        let f = &facts[a];
        for who in callers.iter().filter(|w| *w != a) {
            for c in [ch.as_str(), &dm, &own, ""] {
                let old = old_answer(&pool, f, who, c).await;
                for via in [Via::Mention, Via::Team] {
                    assert_eq!(
                        gate(&pool, f, who, c, via).await,
                        old,
                        "{} {who} {c:?} {via:?}",
                        f.invoke_scope
                    );
                }
                for via in [Via::Group, Via::ChannelAll, Via::AutoMention] {
                    assert_eq!(
                        gate(&pool, f, who, c, via).await,
                        f.invoke_scope == "community"
                    );
                }
                allowed += usize::from(old);
                refused += usize::from(!old);
                // 함수는 소유자로 답하지만 게이트는 거절하는 자리.
                let r = ask(&pool, a, who, Some(c).filter(|c| !c.is_empty())).await;
                if r.allows() && !old {
                    assert_eq!((r.relation.as_str(), who), ("owner", &owner));
                    assert!(matches!(f.invoke_scope.as_str(), "list" | "channel"));
                    kept += 1;
                }
                // 소유자·대리가 아니면 옛 범위로 얻는 것은 1단계뿐이다.
                assert!(r.relation != "allowed" || r.stage == 1);
            }
        }
    }
    assert!(
        allowed > 0 && refused > 0 && kept > 0,
        "{allowed} {refused} {kept}"
    );

    // 꺼지거나 지워진 계정은 범위가 맞아도, 열린 회신권이 있어도 못 부른다.
    let root = one(
        &pool,
        "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
        &[&ch, &owner],
    )
    .await;
    let owned = &facts[&agents[3]];
    assert_eq!(owned.invoke_scope, "owner");
    exec(
        &pool,
        "insert into invoke_reply_grant(grantee_id, granter_id, thread_root_id, expires_at) \
         values ($1::uuid, $2::uuid, $3::uuid, now() + interval '1 hour')",
        &[&bare, &owned.agent_id, &root],
    )
    .await;
    let reply = async || gate_in(&pool, owned, &bare, &ch, Via::Mention, Some(&root)).await;
    let open = &facts[&agents[0]];
    assert_eq!(open.invoke_scope, "community");
    assert!(reply().await);
    for (set, unset) in [
        (
            "update account set disabled_at = now() where id = $1::uuid",
            "update account set disabled_at = null where id = $1::uuid",
        ),
        (
            "update account set deleted_at = now() where id = $1::uuid",
            "update account set deleted_at = null where id = $1::uuid",
        ),
    ] {
        for who in [&bare, &bob, &owner] {
            exec(&pool, set, &[who]).await;
        }
        assert!(!reply().await);
        for (f, who) in [
            (open, &bare),
            (open, &bob),
            (owned, &owner),
            (&facts[&listed], &owner),
        ] {
            assert!(old_answer(&pool, f, who, &ch).await);
            assert!(!gate(&pool, f, who, &ch, Via::Mention).await);
        }
        for who in [&bare, &bob, &owner] {
            exec(&pool, unset, &[who]).await;
        }
        assert!(reply().await);
        assert!(gate(&pool, open, &bob, &ch, Via::Mention).await);
    }
}

/// 쓰기 풀을 여는 확인 — 읽을 표나 함수가 하나라도 모자라면 이름이 나온다.
#[tokio::test]
async fn missing_names_what_the_role_cannot_read() {
    let Some(pool) = pool().await else { return };
    assert!(missing(&pool).await.unwrap().is_empty());
    exec(&pool, "drop function agent_use_items(uuid, jsonb)", &[]).await;
    assert_eq!(
        missing(&pool).await.unwrap(),
        ["agent_use_relation / agent_use_items"]
    );
}
