//! 턴이 돌 기기 고르기(migration 355)를 실제 Postgres 로 본다 — 임대·폴·깨움 예약이 정한 기기로만 간다.
//! 스위치는 프로세스 전역이다 — 시험마다 프로세스와 DB 가 따로라야 한다(`scripts/db-tests.sh`).
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::device_pick::{self as dp, Call, Gate, Place, Pref, Refusal};
use harkroom_server::core::turn_lease::{Issue, issue};
use harkroom_server::core::{run_device, switches};
use harkroom_server::loops::wake as wake_loop;
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &str, args: &[&str]) -> String {
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.fetch_one(pool).await.unwrap()
}

async fn run(pool: &PgPool, sql: &str, args: &[&str]) {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for a in args {
        q = q.bind(*a);
    }
    q.execute(pool).await.unwrap();
}

struct X {
    pool: PgPool,
    write: PgPool,
    owner: String,
    other: String,
    bot: String,
    ch: String,
    /// 주인의 기기 둘과 남의 기기 하나.
    a: String,
    b: String,
    foreign: String,
}

impl X {
    async fn call(&self, root: Option<&str>) -> String {
        let m: String = sqlx::query_scalar(
            "insert into message(channel_id, author_id, body, kind, thread_root_id) \
             values ($1::uuid, $2::uuid, 'hi', 'user', $3::uuid) returning id::text",
        )
        .bind(&self.ch)
        .bind(&self.owner)
        .bind(root)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        run(
            &self.pool,
            "insert into wake(origin, account_id, message_id, reason, wire_id, state, created_at) \
             values ('human_post', $1::uuid, $2::uuid, 'mention', nextval(pg_get_serial_sequence('inbox', 'id')), 'pending', now() - interval '1 minute')",
            &[&self.bot, &m],
        )
        .await;
        m
    }

    async fn pick(&self, message: &str, devices: &[&str], hold: Option<&str>) {
        let list: Vec<String> = devices.iter().map(|s| s.to_string()).collect();
        let mut c = self.write.acquire().await.unwrap();
        dp::write(
            &mut c,
            &self.bot,
            message,
            &list,
            &self.owner,
            &self.bot,
            hold,
        )
        .await
        .unwrap();
    }

    async fn gate(&self, root: &str, call: Call<'_>, op: &str) -> Gate {
        let mut c = self.write.acquire().await.unwrap();
        dp::gate(&mut c, Place::Lease, &self.bot, root, call, op)
            .await
            .unwrap()
    }

    async fn prefer(&self, thread: Option<&str>, device: Option<(&str, bool)>) {
        let pick = device.map(|(d, only)| Pref {
            device: d.into(),
            only,
        });
        assert!(
            dp::set_pref(&self.write, &self.owner, &self.bot, thread, pick.as_ref())
                .await
                .unwrap()
        );
    }

    async fn live(&self, op: &str, on: bool) {
        let sql = if on {
            "update operator set last_seen_at = now() where id = $1::uuid"
        } else {
            "update operator set last_seen_at = now() - interval '1 hour' where id = $1::uuid"
        };
        run(&self.pool, sql, &[op]).await;
    }

    async fn switch(&self, value: &str) {
        run(&self.pool, "insert into switch_value (key, scope, value) values ('HARKROOM_DEVICE_PICK', 'all', $1) on conflict (key, scope) do update set value = excluded.value", &[value]).await;
        switches::reload(&self.pool).await.unwrap();
    }

    async fn check(&self, list: &[&str]) -> Result<Vec<String>, Refusal> {
        let list: Vec<String> = list.iter().map(|s| s.to_string()).collect();
        dp::check(&self.write, &self.bot, None, &list)
            .await
            .unwrap()
    }
}

async fn setup() -> Option<X> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    // 고르기 쓰기는 운영 역할로 돌린다 — 권한이 빠지면 여기서 걸린다.
    let write = match std::env::var("HARKROOM_TEST_WRITE_DATABASE_URL") {
        Ok(w) => PgPool::connect(&w).await.unwrap(),
        Err(_) => pool.clone(),
    };
    let missing = harkroom_server::write::missing_in(&write, dp::DEVICE_PICK_PRIVILEGES, &[])
        .await
        .unwrap();
    assert!(missing.is_empty(), "{missing:?}");
    run_device::enable(pool.clone());
    dp::enable();
    let p = &pool;
    let human = |h: &'static str| async move {
        one(p, "insert into account(handle, display_name, kind, login_id) values ($1, $1, 'human', $1) returning id::text", &[h]).await
    };
    let owner = human("dp-owner").await;
    let other = human("dp-other").await;
    let bot = one(p, "insert into account(handle, display_name, kind) values ('dp-bot', 'dp-bot', 'agent') returning id::text", &[]).await;
    run(
        p,
        "insert into agent_config(account_id, owner_account_id) values ($1::uuid, $2::uuid)",
        &[&bot, &owner],
    )
    .await;
    let ch = one(
        p,
        "insert into channel(name, kind) values ('dp', 'standard') returning id::text",
        &[],
    )
    .await;
    let mut ops = vec![];
    for (who, name) in [(&owner, "dp-a"), (&owner, "dp-b"), (&other, "dp-c")] {
        ops.push(
            one(
                p,
                "insert into operator(owner_account_id, name, token_hash, last_seen_at) \
                 values ($1::uuid, $2, $2, now()) returning id::text",
                &[who, name],
            )
            .await,
        );
    }
    // 두 기기에 다 있는 풀 줄 하나 — 도는 기기는 줄에서 정해진다.
    let line = one(
        p,
        "insert into exec_credential(name, kind, harnesses, operator_id, pool_harness, pool_name) \
         values ('dp-pool', 'pool', '{claude-code}', $1::uuid, 'claude-code', 'dp') returning id::text",
        &[&ops[0]],
    )
    .await;
    for op in &ops[..2] {
        run(p, "insert into credential_presence(credential_id, operator_id, usable, capacity) values ($1::uuid, $2::uuid, 1, 1)", &[&line, op]).await;
    }
    run(
        p,
        "insert into agent_exec_credential(agent_id, credential_id, added_by) values ($1::uuid, $2::uuid, $3::uuid)",
        &[&bot, &line, &owner],
    )
    .await;
    let foreign = ops.pop().unwrap();
    let b = ops.pop().unwrap();
    let a = ops.pop().unwrap();
    let x = X {
        pool,
        write,
        owner,
        other,
        bot,
        ch,
        a,
        b,
        foreign,
    };
    x.switch("on").await;
    Some(x)
}

const FREE: Gate = Gate::Go { pinned: false };
const HERE: Gate = Gate::Go { pinned: true };

#[tokio::test]
async fn a_written_list_goes_to_the_first_live_device_only() {
    let Some(x) = setup().await else { return };
    let m = x.call(None).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, FREE);
    x.pick(&m, &[&x.b, &x.a], None).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.b).await, HERE);
    assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, Gate::NotHere);
    // 부른 글을 모르는 물음도 같은 답이다.
    assert_eq!(x.gate(&m, Call::Waiting, &x.a).await, Gate::NotHere);
    // 앞 기기가 꺼지면 다음 기기다.
    x.live(&x.b, false).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, HERE);
    // 주인이 바뀌면 앞 주인이 시킨 목록은 누구에게도 가지 않는다.
    run(
        &x.pool,
        "update agent_config set owner_account_id = $2::uuid where account_id = $1::uuid",
        &[&x.bot, &x.other],
    )
    .await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, Gate::NotHere);
}

#[tokio::test]
async fn the_lease_goes_only_to_the_picked_device() {
    let Some(x) = setup().await else { return };
    let m = x.call(None).await;
    x.pick(&m, &[&x.b], None).await;
    let refused = issue(&x.pool, &x.bot, &x.a, &m, None).await.unwrap();
    assert!(
        matches!(&refused, Issue::NoClaim { refused, .. } if refused.other_live),
        "{refused:?}"
    );
    let none = one(
        &x.pool,
        "select count(*)::text from secret_turn_lease where agent_id = $1::uuid",
        &[&x.bot],
    )
    .await;
    assert_eq!(none, "0", "거절은 임대를 남기지 않는다");
    let ok = issue(&x.pool, &x.bot, &x.b, &m, None).await.unwrap();
    assert!(matches!(ok, Issue::Ok(_)), "{ok:?}");
}

#[tokio::test]
async fn settings_of_the_owner_apply_and_only_here_never_leaves() {
    let Some(x) = setup().await else { return };
    let m = x.call(None).await;
    x.prefer(None, Some((&x.a, false))).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, HERE);
    assert_eq!(x.gate(&m, Call::Message(&m), &x.b).await, Gate::NotHere);
    x.live(&x.a, false).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.b).await, FREE);
    x.prefer(None, Some((&x.a, true))).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.b).await, Gate::NotHere);
    x.live(&x.a, true).await;
    x.prefer(Some(&m), Some((&x.b, true))).await;
    for op in [&x.a, &x.b] {
        assert_eq!(x.gate(&m, Call::Message(&m), op).await, Gate::NotHere);
    }
    x.prefer(None, None).await;
    assert_eq!(x.gate(&m, Call::Message(&m), &x.b).await, HERE);
    // 주인이 아니면 바꾸지 못한다.
    let p = Pref {
        device: x.a.clone(),
        only: false,
    };
    assert!(
        !dp::set_pref(&x.write, &x.other, &x.bot, None, Some(&p))
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn a_list_is_checked_before_the_call_is_made() {
    let Some(x) = setup().await else { return };
    assert_eq!(
        x.check(&[&x.b, &x.a, &x.b]).await,
        Ok(vec![x.b.clone(), x.a.clone()])
    );
    let missing = "99999999-9999-4999-8999-999999999999";
    for bad in [missing, x.foreign.as_str()] {
        assert_eq!(x.check(&[&x.a, bad]).await, Err(Refusal::Unavailable));
    }
    run(
        &x.pool,
        "update operator set revoked_at = now() where id = $1::uuid",
        &[&x.b],
    )
    .await;
    assert_eq!(x.check(&[&x.b]).await, Err(Refusal::Unavailable));
    x.live(&x.a, false).await;
    assert_eq!(x.check(&[&x.a]).await.unwrap_err().code(), "devices_off");
}

#[tokio::test]
async fn off_and_shadow_change_nothing() {
    let Some(x) = setup().await else { return };
    let m = x.call(None).await;
    x.pick(&m, &[&x.b], None).await;
    for value in ["off", "shadow"] {
        x.switch(value).await;
        assert_eq!(x.gate(&m, Call::Message(&m), &x.a).await, FREE, "{value}");
    }
}

#[tokio::test]
async fn polls_hide_calls_of_other_devices() {
    let Some(x) = setup().await else { return };
    let (m, free) = (x.call(None).await, x.call(None).await);
    x.pick(&m, &[&x.b], None).await;
    let ids = [m.clone(), free.clone()];
    let hidden = |op: Option<String>| {
        let (x, ids) = (&x, &ids);
        async move {
            dp::poll_hidden(&x.write, &x.bot, ids, op.as_deref())
                .await
                .unwrap()
        }
    };
    assert!(hidden(Some(x.b.clone())).await.is_empty());
    for op in [Some(x.a.clone()), None] {
        assert_eq!(
            hidden(op).await.into_iter().collect::<Vec<_>>(),
            [m.clone()]
        );
    }
}

/// 옮기는 예약 — 임대가 정상으로 끝나야 울린다. 만료로 끝나면 접힌다.
#[tokio::test]
async fn a_move_fires_only_after_a_normal_end() {
    let Some(x) = setup().await else { return };
    for normal in [true, false] {
        let m = x.call(None).await;
        let Issue::Ok(lease) = issue(&x.pool, &x.bot, &x.a, &m, None).await.unwrap() else {
            panic!("no lease");
        };
        let line = one(
            &x.pool,
            "insert into message(channel_id, author_id, body, kind, thread_root_id, meta) \
             values ($1::uuid, $2::uuid, 'go', 'user', $3::uuid, '{\"kind\":\"wake\",\"wake\":{}}') returning id::text",
            &[&x.ch, &x.bot, &m],
        )
        .await;
        run(&x.pool, "insert into agent_wake(account_id, channel_id, message_id, wake_at) values ($1::uuid, $2::uuid, $3::uuid, now())", &[&x.bot, &x.ch, &line]).await;
        x.pick(&line, &[&x.b], Some(&lease.lease_id)).await;
        let state = || {
            one(
                &x.pool,
                "select case when fired_at is not null then 'fired' when canceled_at is not null then 'canceled' else 'waiting' end from agent_wake where message_id = $1::uuid",
                std::slice::from_ref(&line.as_str()),
            )
        };
        wake_loop::sweep(&x.pool).await.unwrap();
        assert_eq!(state().await, "waiting");
        if normal {
            run(
                &x.pool,
                "update secret_turn_lease set ended_at = now() where id = $1::uuid",
                &[&lease.lease_id],
            )
            .await;
            dp::lease_ended(&x.write, &lease.lease_id, &x.bot).await;
        } else {
            run(
                &x.pool,
                "update secret_turn_lease set expires_at = now() - interval '1 second' where id = $1::uuid",
                &[&lease.lease_id],
            )
            .await;
        }
        wake_loop::sweep(&x.pool).await.unwrap();
        assert_eq!(state().await, if normal { "fired" } else { "canceled" });
    }
}
