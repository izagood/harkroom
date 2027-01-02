//! 「시켜도 되는 사람」(`core/may_ask.rs`)을 실제 Postgres 에서 본다: 소유자·허용 단계·게스트 · 팀 역할과 묶음에서 빠짐 ·
//! 멈춘 역할 · 거둔 허용은 다음 물음부터 · 넘어온 일은 담당마다, 채널 둘 다 · 연결은 따로 · 모자란 권한.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_proto::judge::YesNo;
use harkroom_server::core::auth_work_shadow::{Closed, SHADOW_PRIVILEGES};
use harkroom_server::core::may_ask::{self, MayAsk, Why};
use harkroom_server::core::use_relation::RELATION_PRIVILEGES;
use harkroom_server::core::wake_origin;
use sqlx::PgPool;

struct World {
    pool: PgPool,
    ch: String,
    owner: String,
    mate: String,
    bot: String,
}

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

async fn human(pool: &PgPool, handle: &str, role: &str) -> String {
    one(
        pool,
        "insert into account(handle, display_name, kind, login_id, role) values ($1, $1, 'human', $1, $2) returning id::text",
        &[handle, role],
    )
    .await
}

async fn agent(pool: &PgPool, handle: &str, scope: &str, owner: &str) -> String {
    let id = one(
        pool,
        "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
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

async fn channel(pool: &PgPool, name: &str, by: &str) -> String {
    one(
        pool,
        "insert into channel(name, kind, visibility, created_by) values ($1, 'standard', 'private', $2::uuid) returning id::text",
        &[name, by],
    )
    .await
}

async fn world() -> Option<World> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    wake_origin::enable();
    // 시험이 만드는 일이 「너무 오래된 일」이 되지 않게 한다.
    exec(
        &pool,
        "update schema_migration_run set ended_at = ended_at - interval '1 day' where name = '287_auth_work_cancel_reach.sql'",
        &[],
    )
    .await;
    let owner = human(&pool, "ma-owner", "member").await;
    let mate = human(&pool, "ma-mate", "member").await;
    let bot = agent(&pool, "ma-bot", "owner", &owner).await;
    let ch = channel(&pool, "ma-room", &owner).await;
    Some(World {
        pool,
        ch,
        owner,
        mate,
        bot,
    })
}

impl World {
    async fn ask(&self, who: &str, agent: &str) -> MayAsk {
        let mut c = self.pool.acquire().await.unwrap();
        may_ask::direct(&mut c, who, agent, Some(&self.ch))
            .await
            .unwrap()
    }

    async fn why(&self, who: &str) -> Option<Why> {
        self.ask(who, &self.bot).await.why()
    }

    /// 대상 id·채널이 빈 글자면 null.
    async fn give(&self, agent: &str, kind: &str, subject: &str, ch: &str, stage: &str) {
        exec(
            &self.pool,
            "insert into agent_use_grant(agent_id, subject_kind, subject_id, channel_id, stage) \
             values ($1::uuid, $2, nullif($3, '')::uuid, nullif($4, '')::uuid, $5::smallint)",
            &[agent, kind, subject, ch, stage],
        )
        .await;
    }

    async fn take_back(&self, agent: &str) {
        exec(
            &self.pool,
            "update agent_use_grant set revoked_at = now() where agent_id = $1::uuid and revoked_at is null",
            &[agent],
        )
        .await;
    }

    async fn role_of(&self, who: &str, role: &str) {
        exec(
            &self.pool,
            "update account set role = $2 where id = $1::uuid",
            &[who, role],
        )
        .await;
    }

    /// 팀 역할을 맡기고 그 묶음을 돌려준다.
    async fn team(&self, agent: &str) -> String {
        let group = one(
            &self.pool,
            "insert into handle_group(handle, display_name) values ('ma-crew', 'Crew') returning id::text",
            &[],
        )
        .await;
        exec(
            &self.pool,
            "insert into agent_role(agent_id, version, granted_by, kind, group_id, duty) values ($1::uuid, 1, $2::uuid, 'team', $3::uuid, 'd')",
            &[agent, &self.owner, &group],
        )
        .await;
        group
    }

    async fn join(&self, group: &str, who: &str) {
        exec(
            &self.pool,
            "insert into handle_group_member(group_id, account_id) values ($1::uuid, $2::uuid)",
            &[group, who],
        )
        .await;
    }

    /// `who` 가 시킨 일. `parent` 가 빈 글자면 뿌리이고, 아니면 그 일의 담당이 넘긴 일이다.
    async fn work(&self, parent: &str, who: &str, agent: &str, ch: &str) -> String {
        let handed = if parent.is_empty() {
            String::new()
        } else {
            one(
                &self.pool,
                "with m as (insert into message(channel_id, author_id, body, kind) \
                    select $3::uuid, assignee_account_id, 'x', 'user' from auth_work where id = $1::uuid returning id, author_id), \
                 d as (insert into team_delegation(message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind) \
                    select id, author_id, $3::uuid, id, now() + interval '1 hour', 'delegate' from m returning id) \
                 insert into team_delegation_item(delegation_id, delegate_account_id) select id, $2::uuid from d returning delegation_id::text",
                &[parent, agent, ch],
            )
            .await
        };
        one(
            &self.pool,
            "insert into auth_work(id, root_id, parent_id, requester_account_id, source_message_id, channel_id, thread_root_id, \
                                   assignee_account_id, assignee_owner_id, delegation_id) \
             select g, coalesce((select root_id from auth_work where id = nullif($1, '')::uuid), g), nullif($1, '')::uuid, $2::uuid, \
                    gen_random_uuid(), $4::uuid, gen_random_uuid(), $3::uuid, c.owner_account_id, nullif($5, '')::uuid \
               from gen_random_uuid() g, agent_config c where c.account_id = $3::uuid returning id::text",
            &[parent, who, agent, ch, &handed],
        )
        .await
    }

    async fn of_work(&self, work: &str, agent: &str) -> Result<Option<Why>, Closed> {
        let mut c = self.pool.acquire().await.unwrap();
        let out = may_ask::of_work(&mut c, work, agent).await.unwrap();
        out.map(|(asker, may)| {
            assert_eq!(asker.may_ask == YesNo::Yes, may.why().is_none());
            may.why()
        })
    }
}

#[tokio::test]
async fn the_owner_and_people_allowed_to_give_work() {
    let Some(w) = world().await else { return };
    assert_eq!(w.why(&w.owner).await, None);
    assert_eq!(w.why(&w.mate).await, Some(Why::NotAllowed));
    for (stage, want) in [("1", Some(Why::LowStage)), ("2", None), ("3", None)] {
        w.give(&w.bot, "person", &w.mate, "", stage).await;
        assert_eq!(w.why(&w.mate).await, want, "{stage}");
        w.take_back(&w.bot).await;
        // 거두면 바로 다음 물음부터다.
        assert_eq!(w.why(&w.mate).await, Some(Why::NotAllowed), "{stage}");
    }
    w.give(&w.bot, "anyone", "", "", "1").await;
    assert_eq!(w.why(&w.mate).await, Some(Why::LowStage));

    let open = agent(&w.pool, "ma-open", "community", &w.owner).await;
    assert_eq!(w.ask(&w.mate, &open).await.why(), Some(Why::LowStage));
    // 에이전트는 시킨 사람이 아니다.
    assert_eq!(w.ask(&w.bot, &open).await.why(), Some(Why::NotPerson));
}

#[tokio::test]
async fn a_guest_is_never_the_asker() {
    let Some(w) = world().await else { return };
    w.give(&w.bot, "person", &w.mate, "", "3").await;
    assert_eq!(w.why(&w.mate).await, None);
    w.role_of(&w.mate, "guest").await;
    assert_eq!(w.why(&w.mate).await, Some(Why::Guest));
    w.role_of(&w.owner, "guest").await;
    assert_eq!(w.why(&w.owner).await, Some(Why::Guest));
    w.role_of(&w.owner, "member").await;
    exec(
        &w.pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[&w.bot],
    )
    .await;
    assert_eq!(w.why(&w.owner).await, Some(Why::AgentOff));
    exec(
        &w.pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[&w.owner],
    )
    .await;
    assert_eq!(w.why(&w.owner).await, Some(Why::NotPerson));
}

#[tokio::test]
async fn a_team_agent_works_for_its_team() {
    let Some(w) = world().await else { return };
    let group = w.team(&w.bot).await;
    let other = human(&w.pool, "ma-other", "member").await;
    w.give(&w.bot, "person", &other, "", "3").await;
    assert_eq!(w.why(&w.owner).await, None);
    assert_eq!(w.why(&w.mate).await, Some(Why::NotMember));
    assert_eq!(w.why(&other).await, Some(Why::NotMember));
    w.join(&group, &w.mate).await;
    assert_eq!(w.why(&w.mate).await, Some(Why::NotAllowed));
    // 허용의 단계가 낮아도 역할이 작업으로 올린다.
    w.give(&w.bot, "group", &group, "", "1").await;
    assert_eq!(w.why(&w.mate).await, None);

    // 이름을 적은 줄은 팀원에게도 먼저다.
    w.give(&w.bot, "person", &w.mate, "", "1").await;
    assert_eq!(w.why(&w.mate).await, Some(Why::LowStage));
    w.take_back(&w.bot).await;
    assert_eq!(w.why(&w.mate).await, Some(Why::NotAllowed));
    w.give(&w.bot, "group", &group, "", "1").await;
    assert_eq!(w.why(&w.mate).await, None);

    w.role_of(&w.mate, "guest").await;
    assert_eq!(w.why(&w.mate).await, Some(Why::Guest));
    w.role_of(&w.mate, "member").await;
    exec(
        &w.pool,
        "delete from handle_group_member where account_id = $1::uuid",
        &[&w.mate],
    )
    .await;
    assert_eq!(w.why(&w.mate).await, Some(Why::NotMember));
}

#[tokio::test]
async fn a_stopped_role_gives_nothing() {
    let Some(w) = world().await else { return };
    let group = w.team(&w.bot).await;
    w.join(&group, &w.mate).await;
    w.give(&w.bot, "group", &group, "", "1").await;
    w.role_of(&w.owner, "guest").await;
    assert_eq!(w.why(&w.mate).await, Some(Why::RoleStopped));
    w.role_of(&w.owner, "member").await;
    assert_eq!(w.why(&w.mate).await, None);
    exec(
        &w.pool,
        "update account set disabled_at = now() where id = $1::uuid",
        &[&w.owner],
    )
    .await;
    assert_eq!(w.why(&w.mate).await, Some(Why::RoleStopped));
}

#[tokio::test]
async fn handed_work_is_checked_for_every_agent_and_both_channels() {
    let Some(w) = world().await else { return };
    let next = agent(&w.pool, "ma-next", "owner", &w.owner).await;
    let last = agent(&w.pool, "ma-last", "owner", &w.owner).await;
    let far = channel(&w.pool, "ma-far", &w.owner).await;
    let root = w.work("", &w.mate, &w.bot, &w.ch).await;
    let mid = w.work(&root, &w.mate, &next, &w.ch).await;
    let end = w.work(&mid, &w.mate, &last, &far).await;

    w.give(&w.bot, "person", &w.mate, "", "2").await;
    assert_eq!(w.of_work(&root, &w.bot).await, Ok(None));
    assert_eq!(w.of_work(&end, &last).await, Ok(Some(Why::NotAllowed)));
    w.give(&next, "person", &w.mate, "", "2").await;
    assert_eq!(w.of_work(&end, &last).await, Ok(Some(Why::NotAllowed)));
    // 한 채널에서만 허용하면 다른 채널에서 온 일은 아니다.
    w.give(&last, "person", &w.mate, &far, "2").await;
    assert_eq!(w.of_work(&end, &last).await, Ok(Some(Why::NotAllowed)));
    w.give(&last, "person", &w.mate, &w.ch, "2").await;
    assert_eq!(w.of_work(&end, &last).await, Ok(None));
    // 가운데 에이전트에서 거두면 그 아래도 닫힌다.
    w.take_back(&next).await;
    assert_eq!(w.of_work(&end, &last).await, Ok(Some(Why::NotAllowed)));
    assert_eq!(w.of_work(&root, &w.bot).await, Ok(None));

    assert_eq!(w.of_work(&end, &w.bot).await, Err(Closed::NotAssignee));
    let none = "99999999-9999-4999-8999-999999999999";
    assert_eq!(w.of_work(none, &w.bot).await, Err(Closed::Broken));
}

#[tokio::test]
async fn a_connector_is_opened_by_name() {
    let Some(w) = world().await else { return };
    let id = one(&w.pool, "select gen_random_uuid()::text", &[]).await;
    exec(
        &w.pool,
        "insert into account_grant(account_id, capability, scope, granted_by) values ($1::uuid, 'api.call', 'connector:' || $2, $3::uuid)",
        &[&w.bot, &id, &w.owner],
    )
    .await;
    w.give(&w.bot, "person", &w.mate, "", "2").await;
    assert!(w.ask(&w.owner, &w.bot).await.connector(&id));
    assert!(!w.ask(&w.mate, &w.bot).await.connector(&id));
    exec(
        &w.pool,
        "update agent_use_grant set api_connector_ids = array[$2::uuid] where agent_id = $1::uuid",
        &[&w.bot, &id],
    )
    .await;
    assert!(w.ask(&w.mate, &w.bot).await.connector(&id));

    // 팀원에게도 그 연결을 적은 줄의 단계로 본다.
    let crew = agent(&w.pool, "ma-crew-bot", "owner", &w.owner).await;
    exec(
        &w.pool,
        "insert into account_grant(account_id, capability, scope, granted_by) values ($1::uuid, 'api.call', 'connector:' || $2, $3::uuid)",
        &[&crew, &id, &w.owner],
    )
    .await;
    let group = w.team(&crew).await;
    w.join(&group, &w.mate).await;
    for (stage, open) in [("1", false), ("2", true)] {
        w.give(&crew, "group", &group, "", stage).await;
        exec(
            &w.pool,
            "update agent_use_grant set api_connector_ids = array[$2::uuid] where agent_id = $1::uuid and revoked_at is null",
            &[&crew, &id],
        )
        .await;
        let may = w.ask(&w.mate, &crew).await;
        assert_eq!(may.yes_no(), YesNo::Yes, "{stage}");
        assert_eq!(may.connector(&id), open, "{stage}");
        w.take_back(&crew).await;
    }
}

#[tokio::test]
async fn the_listed_privileges_are_enough() {
    let Some(w) = world().await else { return };
    let work = w.work("", &w.owner, &w.bot, &w.ch).await;
    exec(&w.pool, "drop role if exists ma_reader", &[]).await;
    exec(&w.pool, "create role ma_reader", &[]).await;
    exec(&w.pool, "grant usage on schema public to ma_reader", &[]).await;
    let all = [may_ask::PRIVILEGES, RELATION_PRIVILEGES, SHADOW_PRIVILEGES].concat();
    for (what, _) in all {
        let sql = match what.split_once('.') {
            Some((t, c)) => format!("grant select ({c}) on {t} to ma_reader"),
            None => format!("grant select on {what} to ma_reader"),
        };
        sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
            .execute(&w.pool)
            .await
            .unwrap();
    }
    let mut tx = w.pool.begin().await.unwrap();
    sqlx::query("set local role ma_reader")
        .execute(&mut *tx)
        .await
        .unwrap();
    let out = may_ask::of_work(&mut tx, &work, &w.bot).await.unwrap();
    assert_eq!(out.unwrap().0.may_ask, YesNo::Yes);
    tx.rollback().await.unwrap();
    exec(&w.pool, "drop owned by ma_reader", &[]).await;
    exec(&w.pool, "drop role ma_reader", &[]).await;
}
