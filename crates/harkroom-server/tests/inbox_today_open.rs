//! 「내 차례」(`GET /inbox/today/open`)가 인박스 전체를 잇던 옛 질의와 **같은 답**을 내는지 실제 Postgres 로 본다.
//! 옛 질의의 판정은 [`REFERENCE`] 에 그대로 남긴다 — 빠르게 고친 질의가 줄을 빠뜨리면 여기서 갈린다.
//! `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다(CI 는 `scripts/db-tests.sh` 가 넘긴다).
use harkroom_server::inbox_today::{mark_cards_seen, open_body};
use serde_json::{Value, json};
use sqlx::PgPool;

const ME: &str = "00000000-0000-0000-0000-0000000000a1";

/// 고치기 전의 판정: 계정의 인박스 줄 **전부**를 글과 이어 물음·실패·권한·스레드 상태를 고른다(나이는 두 곳 모두 7일·24시간).
const REFERENCE: &str = "with r as (
    select distinct on (m.id) m.id, coalesce(m.thread_root_id, m.id) as root, m.author_id, m.created_at, m.seq, m.meta
      from inbox i join message m on m.id = i.message_id join channel c on c.id = m.channel_id
     where i.account_id = $1::uuid and m.deleted_at is null
       and ((c.kind = 'standard' and c.visibility = 'public')
            or exists (select 1 from channel_member v where v.channel_id = c.id and v.account_id = $1::uuid))
     order by m.id
  ), roots as (select distinct root from r),
  asks as (
    select r.* from r
     where r.meta->>'kind' = 'ask' and r.meta->'ask'->>'answeredWith' is null and r.meta->'ask'->>'closedAt' is null
       and r.meta->'ask'->>'mirrorOf' is null and not (r.meta ? 'permissionRequest')
       and r.created_at > now() - case when r.meta ? 'mergeDenial' then interval '24 hours' else interval '7 days' end
       and ((r.meta->'ask'->'to'->>'kind' = 'human' and $2::boolean)
         or (r.meta->'ask'->'to'->>'kind' = 'account' and r.meta->'ask'->'to'->>'accountId' = $1::text))
  ), fails as (
    select r.* from r
     where $2::boolean and r.meta->>'kind' = 'failure' and r.meta->'failure'->>'code' is distinct from 'canceled' and r.created_at > now() - interval '7 days'
       and not exists (
         select 1 from message x
          where (x.id = r.root or x.thread_root_id = r.root) and x.deleted_at is null and x.seq > r.seq
            and (x.kind in ('progress', 'wake') or x.meta->>'kind' = 'report' or x.author_id = r.author_id))
  ), perms as (
    select pr.card_message_id, pr.thread_root_id as root
      from permission_request pr join agent_config ac on ac.account_id = pr.agent_id join channel c on c.id = pr.channel_id
     where ac.owner_account_id = $1::uuid and pr.status = 'pending' and pr.expires_at > now()
       and ((c.kind = 'standard' and c.visibility = 'public')
            or exists (select 1 from channel_member v where v.channel_id = c.id and v.account_id = $1::uuid))
  ), st as (
    select ts.root_id, ts.status from thread_status ts join roots on roots.root = ts.root_id
     where not (ts.status = 'stuck' and ts.updated_at <= now() - interval '7 days')
  ), items as (
    select 'ask' as kind, id, root,
           exists (select 1 from asks b where b.id <> a.id and b.root = a.root and b.author_id = a.author_id
                    and floor(extract(epoch from b.created_at) * 1000) > floor(extract(epoch from a.created_at) * 1000)) as newer
      from asks a
    union all select 'blocked', id, root, false from fails
    union all select 'permission', card_message_id, root, false from perms
    union all select 'blocked', root_id, root_id, false from st
     where status = 'stuck' and root_id not in (select root from fails)
  )
  select jsonb_build_object(
    'items', (select coalesce(jsonb_agg(jsonb_build_array(kind, id, root, case
         when root in (select root_id from st where status = 'done') then 'thread_done' when newer then 'newer_card' end)
         order by kind, id, root), '[]') from items),
    'running', (select count(*) from st where status in ('running', 'received')),
    'waiting', (select count(*) from st where status in ('waiting', 'my-turn')))";

async fn reference(pool: &PgPool, account: &str, human: bool) -> Value {
    sqlx::query_scalar(REFERENCE)
        .bind(account)
        .bind(human)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// 답을 [`REFERENCE`] 와 같은 꼴로 줄인다.
fn reduced(body: &Value) -> Value {
    let mut items: Vec<Value> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| json!([i["kind"], i["messageId"], i["threadRootId"], i["staleHint"]]))
        .collect();
    items.sort_by_key(|v| v.to_string());
    json!({ "items": items, "running": body["counts"]["running"], "waiting": body["counts"]["waiting"] })
}

fn sorted(mut v: Value) -> Value {
    v["items"]
        .as_array_mut()
        .unwrap()
        .sort_by_key(|v| v.to_string());
    v
}

async fn exec(pool: &PgPool, sql: &'static str) {
    sqlx::raw_sql(sql).execute(pool).await.unwrap();
}

async fn pool() -> Option<PgPool> {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return None;
    };
    Some(PgPool::connect(&url).await.unwrap())
}

const PEOPLE: &str = "
  insert into account(id, handle, display_name, kind, login_id) values
    ('00000000-0000-0000-0000-0000000000a1', 'me', 'me', 'human', 'me');
  insert into account(id, handle, display_name, kind) values
    ('00000000-0000-0000-0000-0000000000b1', 'bot1', 'bot1', 'agent'),
    ('00000000-0000-0000-0000-0000000000b2', 'bot2', 'bot2', 'agent');
  insert into agent_config(account_id, owner_account_id) values
    ('00000000-0000-0000-0000-0000000000b1', '00000000-0000-0000-0000-0000000000a1');
  insert into channel(id, name, kind, visibility) values
    ('00000000-0000-0000-0000-0000000000c1', 'open', 'standard', 'public'),
    ('00000000-0000-0000-0000-0000000000c2', 'hidden', 'standard', 'private');";

/// 오래된 스레드에 남은 것들 — 하나씩 이름을 붙여 본다.
#[tokio::test]
async fn old_but_open_things_stay_listed() {
    let Some(pool) = pool().await else { return };
    exec(&pool, PEOPLE).await;
    // 스레드 머리 여섯 — 모두 60일 됐고, 인박스 줄도 그때 것 하나뿐이다.
    exec(&pool, "
      insert into message(id, channel_id, author_id, body, kind, created_at)
        select ('00000000-0000-0000-0001-00000000000' || g)::uuid, '00000000-0000-0000-0000-0000000000c1',
               '00000000-0000-0000-0000-0000000000b1', 'root', 'user', now() - interval '60 days' from generate_series(1, 6) g;
      insert into inbox(account_id, message_id, reason, created_at, read_at)
        select '00000000-0000-0000-0000-0000000000a1', id, 'mention', created_at, now() from message
         where id <> '00000000-0000-0000-0001-000000000006';
      insert into message(id, channel_id, thread_root_id, author_id, body, kind, meta, created_at) values
        ('00000000-0000-0000-0002-000000000001', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000001',
         '00000000-0000-0000-0000-0000000000b1', 'q', 'user',
         '{\"kind\":\"ask\",\"ask\":{\"question\":\"q\",\"options\":[],\"to\":{\"kind\":\"human\"}}}', now() - interval '6 days 23 hours'),
        ('00000000-0000-0000-0002-000000000002', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000002',
         '00000000-0000-0000-0000-0000000000b1', 'f', 'user', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}', now() - interval '6 days 23 hours');
      insert into inbox(account_id, message_id, reason, created_at, read_at)
        select '00000000-0000-0000-0000-0000000000a1', id, 'mention', created_at, now() from message where thread_root_id is not null;
      insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, created_at, expires_at)
        values ('00000000-0000-0000-0000-0000000000b1', 'tool', 'old', 'r', '00000000-0000-0000-0000-0000000000c1',
                '00000000-0000-0000-0001-000000000003', now() - interval '40 days', now() + interval '1 day'),
               ('00000000-0000-0000-0000-0000000000b1', 'tool', 'no-inbox', 'r', '00000000-0000-0000-0000-0000000000c1',
                '00000000-0000-0000-0001-000000000006', now() - interval '40 days', now() + interval '1 day');
      insert into thread_status(root_id, status, emoji, updated_at) values
        ('00000000-0000-0000-0001-000000000001', 'done', 'x', now() - interval '50 days'),
        ('00000000-0000-0000-0001-000000000003', 'waiting', 'x', now() - interval '50 days'),
        ('00000000-0000-0000-0001-000000000004', 'stuck', 'x', now() - interval '6 days'),
        ('00000000-0000-0000-0001-000000000005', 'running', 'x', now() - interval '50 days'),
        ('00000000-0000-0000-0001-000000000006', 'done', 'x', now() - interval '50 days');").await;
    let body = open_body(&pool, ME, true, true).await.unwrap();
    assert_eq!(reduced(&body), sorted(reference(&pool, ME, true).await));
    let hint = |kind: &str, root: &str| {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| {
                i["kind"] == kind
                    && i["threadRootId"]
                        .as_str()
                        .is_some_and(|r| r.ends_with(root))
            })
            .unwrap_or_else(|| panic!("{kind} {root} 이 빠졌다: {body}"))["staleHint"]
            .clone()
    };
    assert_eq!(hint("ask", "1"), "thread_done");
    assert_eq!(hint("blocked", "2"), Value::Null);
    assert_eq!(hint("permission", "3"), Value::Null);
    assert_eq!(hint("blocked", "4"), Value::Null);
    // 인박스에 든 적 없는 스레드의 권한 요청도 선다. 그 스레드의 상태는 내 것이 아니라 표지를 달지 않는다.
    assert_eq!(hint("permission", "6"), Value::Null);
    assert_eq!(body["counts"], json!({ "running": 1, "waiting": 1 }));

    // `counts=0` 은 수만 뺀다.
    let lite = open_body(&pool, ME, true, false).await.unwrap();
    assert_eq!(lite["items"], body["items"]);
    assert_eq!(lite["counts"], Value::Null);
}

/// 상태·나이·공개 범위·삭제·받는 사람을 마구 섞은 스레드 200개에서 옛 판정과 견준다.
#[tokio::test]
async fn random_threads_match_the_old_query() {
    let Some(pool) = pool().await else { return };
    exec(&pool, PEOPLE).await;
    exec(&pool, "
      select setseed(0.42);
      create table t as select g, gen_random_uuid() as id, now() - random() * interval '20 days' as at,
             case when random() < 0.15 then '00000000-0000-0000-0000-0000000000c2'::uuid else '00000000-0000-0000-0000-0000000000c1'::uuid end as ch
        from generate_series(1, 200) g;
      create table x as select case when n = 0 then t.id else gen_random_uuid() end as id, t.id as root, ch, n,
             least(now(), at + n * random() * interval '2 days') as at, random() as k, random() as who, random() as a, random() as d
        from t, generate_series(0, 7) n;
      insert into message(id, channel_id, thread_root_id, author_id, body, kind, meta, created_at, deleted_at)
        select id, ch, case when n = 0 then null else root end,
               case when who < 0.6 then '00000000-0000-0000-0000-0000000000b1'::uuid else '00000000-0000-0000-0000-0000000000b2'::uuid end,
               'm', case when k > 0.97 then 'progress' else 'user' end,
               case when k < 0.45 then jsonb_build_object('kind', 'ask', 'ask', jsonb_build_object('question', 'q', 'options', '[]'::jsonb, 'to',
                      case when who < 0.7 then '{\"kind\":\"human\"}'::jsonb
                           when who < 0.85 then '{\"kind\":\"account\",\"accountId\":\"00000000-0000-0000-0000-0000000000a1\"}'
                           else '{\"kind\":\"account\",\"accountId\":\"00000000-0000-0000-0000-0000000000b2\"}' end)
                      || case when a < 0.2 then '{\"answeredWith\":\"ok\"}'::jsonb when a < 0.3 then '{\"closedAt\":\"2026-01-01T00:00:00Z\"}'
                              when a < 0.35 then '{\"mirrorOf\":\"x\"}' when a < 0.4 then '{\"answeredWith\":null}' else '{}' end)
                      || case when a > 0.9 then '{\"mergeDenial\":{}}'::jsonb when a > 0.85 then '{\"permissionRequest\":{}}' else '{}' end
                    when k < 0.7 then '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}'
                    when k < 0.73 then '{\"kind\":\"report\"}' else '{}' end,
               at, case when d < 0.1 then now() end
          from x order by at;
      insert into inbox(account_id, message_id, reason, created_at)
        select a.id, x.id, 'mention', x.at from x, account a, generate_series(1, 2) twice where random() < 0.25;
      insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at)
        select '00000000-0000-0000-0000-0000000000b1', 'tool', 't' || g, 'r', ch, id, now() + (random() - 0.3) * interval '3 days'
          from t where g % 5 = 0;
      insert into thread_status(root_id, status, emoji, updated_at)
        select id, (array['received', 'running', 'waiting', 'my-turn', 'stuck', 'stuck', 'done', 'done'])[1 + floor(random() * 8)::int], 'x',
               now() - random() * interval '14 days' from t where random() < 0.9;").await;
    for member in [false, true] {
        if member {
            exec(
                &pool,
                "insert into channel_member(channel_id, account_id)
              select '00000000-0000-0000-0000-0000000000c2', id from account",
            )
            .await;
        }
        for (account, human) in [(ME, true), ("00000000-0000-0000-0000-0000000000b2", false)] {
            let want = sorted(reference(&pool, account, human).await);
            let body = open_body(&pool, account, human, true).await.unwrap();
            assert_eq!(body["truncated"], json!(false), "자르면 견줄 수 없다");
            assert_eq!(reduced(&body), want);
            assert!(
                want["waiting"].as_i64().unwrap() > 5,
                "자료가 비었다: {want}"
            );
            let lite = open_body(&pool, account, human, false).await.unwrap();
            assert_eq!(lite["items"], body["items"]);
        }
    }
}

/// 서버가 에이전트 이름으로 세운 알림 줄(조용할 때 한 줄·막힘 풀림)은 막힌 줄을 내리지 않는다 — 그 에이전트가 실제로 말하면 내려간다.
#[tokio::test]
async fn server_lines_keep_a_failure_listed() {
    let Some(pool) = pool().await else { return };
    exec(&pool, PEOPLE).await;
    exec(&pool, "
      insert into message(id, channel_id, author_id, body, kind)
        select ('00000000-0000-0000-0001-00000000000' || g)::uuid, '00000000-0000-0000-0000-0000000000c1',
               '00000000-0000-0000-0000-0000000000a1', 'root', 'user' from generate_series(1, 3) g;
      insert into message(channel_id, thread_root_id, author_id, body, kind, meta)
        select channel_id, id, '00000000-0000-0000-0000-0000000000b1', 'f', 'user', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}'
          from message order by id;
      insert into inbox(account_id, message_id, reason)
        select '00000000-0000-0000-0000-0000000000a1', id, 'mention' from message where thread_root_id is not null;
      insert into message(channel_id, thread_root_id, author_id, body, kind, meta) values
        ('00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000001', '00000000-0000-0000-0000-0000000000b1', 'l', 'progress',
         '{\"quietLine\":{\"minutes\":40,\"hidden\":true}}'),
        ('00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000002', '00000000-0000-0000-0000-0000000000b1', 'l', 'progress',
         '{\"stuckResolved\":{\"cardId\":\"k\"}}'),
        ('00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000003', '00000000-0000-0000-0000-0000000000b1', 'l', 'progress', '{}');").await;
    let blocked = async || {
        let body = open_body(&pool, ME, true, false).await.unwrap();
        let mut roots: Vec<String> = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == "blocked")
            .map(|i| i["threadRootId"].as_str().unwrap()[35..].to_owned())
            .collect();
        roots.sort();
        roots
    };
    assert_eq!(blocked().await, ["1", "2"]);
    exec(&pool, "
      insert into message(channel_id, thread_root_id, author_id, body, kind)
        select channel_id, id, '00000000-0000-0000-0000-0000000000b1', 'done', 'user' from message where thread_root_id is null;").await;
    assert!(blocked().await.is_empty());
}

/// 화면이 스레드를 열지 않고 그릴 값 — 제목·추천·실패 표지·부를 수 있나·막힌 부름·권한 카드.
#[tokio::test]
async fn items_carry_the_values_the_list_draws() {
    let Some(pool) = pool().await else { return };
    exec(&pool, PEOPLE).await;
    // b1 은 내 에이전트(호출 범위 owner), b2 는 남의 에이전트(owner), b3 은 커뮤니티, b4 는 꺼진 커뮤니티 에이전트.
    exec(&pool, "
      insert into account(id, handle, display_name, kind, login_id) values
        ('00000000-0000-0000-0000-0000000000a2', 'other', 'other', 'human', 'other');
      insert into account(id, handle, display_name, kind, disabled_at) values
        ('00000000-0000-0000-0000-0000000000b3', 'bot3', 'bot3', 'agent', null),
        ('00000000-0000-0000-0000-0000000000b4', 'bot4', 'bot4', 'agent', now());
      insert into agent_config(account_id, owner_account_id, invoke_scope) values
        ('00000000-0000-0000-0000-0000000000b2', '00000000-0000-0000-0000-0000000000a2', 'owner'),
        ('00000000-0000-0000-0000-0000000000b3', '00000000-0000-0000-0000-0000000000a2', 'community'),
        ('00000000-0000-0000-0000-0000000000b4', '00000000-0000-0000-0000-0000000000a2', 'community');
      update agent_config set invoke_scope = 'owner' where account_id = '00000000-0000-0000-0000-0000000000b1';
      insert into message(id, channel_id, author_id, body, kind, deleted_at)
        select ('00000000-0000-0000-0001-00000000000' || g)::uuid, '00000000-0000-0000-0000-0000000000c1',
               '00000000-0000-0000-0000-0000000000a1', 'root ' || g, 'user', case when g = 6 then now() end from generate_series(1, 6) g;
      insert into thread_title(thread_root_id, agent_title) values
        ('00000000-0000-0000-0001-000000000001', 'agent title'), ('00000000-0000-0000-0001-000000000006', 'gone title');
      insert into message(id, channel_id, thread_root_id, author_id, body, kind, meta) values
        ('00000000-0000-0000-0002-000000000001', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000001',
         '00000000-0000-0000-0000-0000000000b1', 'q', 'user',
         '{\"kind\":\"ask\",\"ask\":{\"prompt\":\"q\",\"options\":[{\"id\":\"a\",\"label\":\"A\",\"recommended\":true},{\"id\":\"b\",\"label\":\"B\"}],\"to\":{\"kind\":\"human\"}}}'),
        ('00000000-0000-0000-0002-000000000002', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000002',
         '00000000-0000-0000-0000-0000000000b2', 'f', 'user', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\",\"code\":\"account_gate\",\"retryable\":true}}'),
        ('00000000-0000-0000-0002-000000000003', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000003',
         '00000000-0000-0000-0000-0000000000b3', 'f', 'user', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}'),
        ('00000000-0000-0000-0002-000000000004', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000004',
         '00000000-0000-0000-0000-0000000000b4', 'f', 'user', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}'),
        ('00000000-0000-0000-0002-000000000005', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000005',
         '00000000-0000-0000-0000-0000000000b1', 'card', 'user',
         '{\"kind\":\"ask\",\"permissionRequest\":{\"kind\":\"command\",\"warnings\":[\"reads_file\"],\"files\":[{\"path\":\"/k\",\"preview\":\"SECRET-ish\"}]},\"ask\":{\"options\":[{\"id\":\"approve_once\",\"label\":\"once\"}],\"to\":{\"kind\":\"human\"}}}'),
        ('00000000-0000-0000-0002-000000000006', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000006',
         '00000000-0000-0000-0000-0000000000b1', 'f', 'user', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}');
      insert into inbox(account_id, message_id, reason)
        select '00000000-0000-0000-0000-0000000000a1', id, 'mention' from message where thread_root_id is not null;
      insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, card_message_id, expires_at)
        values ('00000000-0000-0000-0000-0000000000b1', 'command', 'kubectl x', 'r', '00000000-0000-0000-0000-0000000000c1',
                '00000000-0000-0000-0001-000000000005', '00000000-0000-0000-0002-000000000005', now() + interval '1 day');
      -- 스레드 2: 내가 b2 를 불렀다가 막혔다. 스레드 3: 막힌 것은 남이 부른 것이다.
      insert into message(channel_id, thread_root_id, author_id, body, kind, meta) values
        ('00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000002', '00000000-0000-0000-0000-0000000000a1', '@bot2', 'user', '{\"mentionDenied\":[\"bot2\"]}'),
        ('00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000003', '00000000-0000-0000-0000-0000000000a2', '@bot3', 'user', '{\"mentionDenied\":[\"bot3\"]}');").await;
    let get = |body: &Value, n: &str| -> Value {
        body["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["threadRootId"].as_str().is_some_and(|r| r.ends_with(n)))
            .unwrap_or_else(|| panic!("{n} 이 빠졌다: {body}"))
            .clone()
    };
    let body = open_body(&pool, ME, true, true).await.unwrap();
    let ask = get(&body, "1");
    assert_eq!(
        ask["threadTitle"],
        json!({ "agent": "agent title", "manual": null })
    );
    assert_eq!(ask["threadExcerpt"], "root 1");
    assert_eq!(
        ask["options"],
        json!([{ "id": "a", "label": "A", "recommended": true }, { "id": "b", "label": "B" }])
    );
    assert!(ask.get("failure").is_none() && ask.get("canInvoke").is_none());

    let denied = get(&body, "2");
    assert_eq!(
        denied["failure"],
        json!({ "code": "account_gate", "retryable": true })
    );
    assert_eq!(denied["canInvoke"], false);
    assert!(denied["callDeniedAt"].is_string());
    assert!(denied.get("threadTitle").is_none());

    let open = get(&body, "3");
    assert_eq!(open["failure"], json!({ "code": null, "retryable": null }));
    assert_eq!(open["canInvoke"], true);
    assert!(
        open.get("callDeniedAt").is_none(),
        "남의 막힌 부름은 싣지 않는다"
    );
    assert_eq!(get(&body, "4")["canInvoke"], false, "꺼진 에이전트");

    let perm = get(&body, "5");
    assert_eq!(perm["permissionRequest"]["kind"], "command");
    assert_eq!(
        perm["permissionRequest"]["files"],
        json!([{ "path": "/k" }])
    );
    assert_eq!(
        perm["permissionOptions"],
        json!([{ "id": "approve_once", "label": "once" }])
    );

    let gone = get(&body, "6");
    assert!(
        gone.get("threadTitle").is_none() && gone.get("threadExcerpt").is_none(),
        "지워진 머리"
    );
    assert_eq!(gone["canInvoke"], true, "내 에이전트");

    // 한 번 답할 수 있게 한 허락이 있으면 그 스레드에서만 부를 수 있다.
    exec(&pool, "insert into invoke_reply_grant(granter_id, grantee_id, thread_root_id, expires_at) values
      ('00000000-0000-0000-0000-0000000000b2', '00000000-0000-0000-0000-0000000000a1', '00000000-0000-0000-0001-000000000002', now() + interval '1 hour');").await;
    let again = open_body(&pool, ME, true, true).await.unwrap();
    assert_eq!(get(&again, "2")["canInvoke"], true);
}

/// 카드마다의 「봤음」 — 본 카드만 새것이 아니게 되고, 볼 수 없는 글·없는 글은 적히지 않으며, 다시 막힌 스레드는 다시 새것이다.
#[tokio::test]
async fn cards_are_seen_one_by_one() {
    let Some(pool) = pool().await else { return };
    exec(&pool, PEOPLE).await;
    exec(&pool, "
      insert into message(id, channel_id, author_id, body, kind, created_at)
        select ('00000000-0000-0000-0001-00000000000' || g)::uuid,
               case when g = 3 then '00000000-0000-0000-0000-0000000000c2'::uuid else '00000000-0000-0000-0000-0000000000c1'::uuid end,
               '00000000-0000-0000-0000-0000000000b1', 'q', 'user', now() - interval '1 hour' from generate_series(1, 3) g;
      update message set meta = '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}' where id = '00000000-0000-0000-0001-000000000001';
      insert into inbox(account_id, message_id, reason) select '00000000-0000-0000-0000-0000000000a1', id, 'mention' from message;
      insert into thread_status(root_id, status, emoji, updated_at) values
        ('00000000-0000-0000-0001-000000000002', 'stuck', 'x', now() - interval '1 hour');").await;
    let is_new = |body: &Value| -> Vec<(String, bool)> {
        let mut v: Vec<(String, bool)> = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                let id = i["messageId"].as_str().unwrap();
                (id[id.len() - 1..].to_owned(), i["isNew"].as_bool().unwrap())
            })
            .collect();
        v.sort();
        v
    };
    let id = |n: u8| format!("00000000-0000-0000-0001-00000000000{n}");
    let fresh = open_body(&pool, ME, true, true).await.unwrap();
    assert_eq!(is_new(&fresh), [("1".into(), true), ("2".into(), true)]);

    // 볼 수 없는 채널의 글과 없는 글만 보내면 아무것도 적지 않는다.
    mark_cards_seen(&pool, ME, &[id(3), id(9)]).await.unwrap();
    let rows: i64 = sqlx::query_scalar("select count(*) from inbox_view_cursor")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 0);

    mark_cards_seen(&pool, ME, &[id(1), id(3)]).await.unwrap();
    let one = open_body(&pool, ME, true, true).await.unwrap();
    assert_eq!(is_new(&one), [("1".into(), false), ("2".into(), true)]);
    assert_eq!(one["seenAt"], Value::Null, "목록 전체를 본 것은 아니다");
    let keys: Vec<String> =
        sqlx::query_scalar("select jsonb_object_keys(seen_cards) from inbox_view_cursor")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(keys, [id(1)]);

    // 둘째를 더해도 첫째는 남고, 오래된 표지는 쓸 때 버린다.
    exec(
        &pool,
        "update inbox_view_cursor set seen_cards = seen_cards || '{\"old\": 1000}'",
    )
    .await;
    mark_cards_seen(&pool, ME, &[id(2)]).await.unwrap();
    let both = open_body(&pool, ME, true, true).await.unwrap();
    assert_eq!(is_new(&both), [("1".into(), false), ("2".into(), false)]);
    let n: i64 =
        sqlx::query_scalar("select count(*) from inbox_view_cursor, jsonb_object_keys(seen_cards)")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(n, 2);

    exec(
        &pool,
        "update thread_status set updated_at = now() + interval '1 second'",
    )
    .await;
    let again = open_body(&pool, ME, true, true).await.unwrap();
    assert_eq!(is_new(&again), [("1".into(), false), ("2".into(), true)]);
}

/// 허락을 기다리다 만료된 일은 「못 한 일」에 남고, 이어진 뒤에만 빠진다. 기다리는 허락에는 그 일이 멈췄는지와 같이 기다리는 스레드 수가 실린다.
#[tokio::test]
async fn an_expired_permission_stays_until_the_work_moves_on() {
    let Some(pool) = pool().await else { return };
    exec(&pool, PEOPLE).await;
    // 스레드 1 만료만 · 2 에이전트가 글만 썼다 · 3 보고했다 · 4 사람이 썼다 · 5 다시 청했다(기다림) · 6 끝났다 · 7 오래됐다 ·
    // 8 기다리는 허락(7 도 같이 기다린다) · 9 는 1 의 카드를 같이 기다렸다.
    exec(&pool, "
      insert into message(id, channel_id, author_id, body, kind, created_at)
        select ('00000000-0000-0000-0001-00000000000' || g)::uuid, '00000000-0000-0000-0000-0000000000c1',
               '00000000-0000-0000-0000-0000000000a1', 'root', 'user', now() - interval '9 days' from generate_series(1, 9) g;
      insert into message(id, channel_id, thread_root_id, author_id, body, kind, meta, created_at)
        select ('00000000-0000-0000-0002-00000000000' || g)::uuid, '00000000-0000-0000-0000-0000000000c1',
               ('00000000-0000-0000-0001-00000000000' || g)::uuid, '00000000-0000-0000-0000-0000000000b1', 'card', 'user',
               '{\"kind\":\"ask\",\"permissionRequest\":{\"kind\":\"tool\"},\"ask\":{\"options\":[],\"to\":{\"kind\":\"human\"}}}', now() - interval '3 days'
          from generate_series(1, 8) g;
      insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, card_message_id, status, created_at, expires_at)
        select '00000000-0000-0000-0000-0000000000b1', 'tool', 't' || g, 'why', '00000000-0000-0000-0000-0000000000c1',
               ('00000000-0000-0000-0001-00000000000' || g)::uuid, ('00000000-0000-0000-0002-00000000000' || g)::uuid,
               case when g = 8 then 'pending' else 'expired' end, now() - interval '9 days',
               case g when 7 then now() - interval '8 days' when 8 then now() + interval '1 day' else now() - interval '1 day' end
          from generate_series(1, 8) g;
      insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, expires_at)
        values ('00000000-0000-0000-0000-0000000000b1', 'tool', 'again', 'r', '00000000-0000-0000-0000-0000000000c1',
                '00000000-0000-0000-0001-000000000005', now() + interval '1 day');
      insert into message(channel_id, thread_root_id, author_id, body, kind, meta) values
        ('00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000002', '00000000-0000-0000-0000-0000000000b1', 'expired', 'user', '{}'),
        ('00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000003', '00000000-0000-0000-0000-0000000000b1', 'done', 'user', '{\"kind\":\"report\"}'),
        ('00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000004', '00000000-0000-0000-0000-0000000000a1', 'never mind', 'user', '{}'),
        ('00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0001-000000000009', '00000000-0000-0000-0000-0000000000b1', 'mirror', 'user',
         '{\"kind\":\"ask\",\"ask\":{\"mirrorOf\":\"00000000-0000-0000-0002-000000000001\",\"closedAt\":\"x\"},\"permissionMirror\":{\"sameRequest\":true}}');
      update message set created_at = now() - interval '2 days' where body = 'mirror';
      update message set meta = jsonb_set(meta, '{permissionRequest,alsoThreads}', '[\"00000000-0000-0000-0001-000000000007\"]')
       where id = '00000000-0000-0000-0002-000000000008';
      insert into thread_title(thread_root_id, agent_title) values ('00000000-0000-0000-0001-000000000007', 'seventh');
      insert into thread_status(root_id, status, emoji, updated_at) values
        ('00000000-0000-0000-0001-000000000006', 'done', 'x', now());").await;
    let body = open_body(&pool, ME, true, false).await.unwrap();
    let of = |body: &Value, kind: &str| -> Vec<(String, Value)> {
        let mut v: Vec<(String, Value)> = body["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == kind)
            .map(|i| {
                let r = i["threadRootId"].as_str().unwrap();
                (r[r.len() - 1..].to_owned(), i.clone())
            })
            .collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    };
    let lapsed = of(&body, "blocked");
    assert_eq!(
        lapsed.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(),
        ["1", "2", "9"],
        "{body}"
    );
    assert_eq!(
        lapsed[0].1["lapsedPermission"],
        json!({ "kind": "tool", "reason": "why" })
    );
    assert_eq!(lapsed[0].1["question"], "t1");
    assert!(lapsed[0].1.get("failure").is_none());
    let waits = of(&body, "permission");
    assert_eq!(
        waits
            .iter()
            .map(|x| (x.0.as_str(), &x.1["stopped"]))
            .collect::<Vec<_>>(),
        [("5", &json!(true)), ("8", &json!(true))]
    );
    assert_eq!(
        waits[1].1["alsoThreads"][0]["threadTitle"]["agent"],
        "seventh"
    );
    assert_eq!(lapsed[0].1["canInvoke"], true);
    // 같이 기다리는 스레드까지 모두 일이 이어지고 있을 때만 멈추지 않은 것이다.
    for (thread, stopped) in [("8", true), ("7", false)] {
        sqlx::query(
            "insert into agent_wake(account_id, channel_id, message_id, wake_at) \
             values ('00000000-0000-0000-0000-0000000000b1', '00000000-0000-0000-0000-0000000000c1', ('00000000-0000-0000-0001-00000000000' || $1::text)::uuid, now() + interval '1 hour')",
        )
        .bind(thread)
        .execute(&pool)
        .await
        .unwrap();
        let body = open_body(&pool, ME, true, false).await.unwrap();
        assert_eq!(of(&body, "permission")[1].1["stopped"], stopped, "{thread}");
    }
    // 남의 에이전트 일은 보이지 않는다.
    let other = open_body(&pool, "00000000-0000-0000-0000-0000000000b2", false, false)
        .await
        .unwrap();
    assert_eq!(other["items"], json!([]));
}

/// 200개가 넘으면 일이 멈춘 오래된 허락과 질문을 먼저 남긴다 — 새 막힘에 밀려 빠지지 않는다.
#[tokio::test]
async fn a_long_list_keeps_what_i_have_to_decide() {
    let Some(pool) = pool().await else { return };
    exec(&pool, PEOPLE).await;
    exec(&pool, "
      insert into message(id, channel_id, author_id, body, kind, meta, created_at)
        select gen_random_uuid(), '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0000-0000000000b1', 'f', 'user',
               '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}', now() - interval '1 hour' from generate_series(1, 205);
      insert into message(id, channel_id, author_id, body, kind, created_at) values
        ('00000000-0000-0000-0001-000000000001', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0000-0000000000a1', 'root', 'user', now() - interval '20 hours');
      insert into inbox(account_id, message_id, reason) select '00000000-0000-0000-0000-0000000000a1', id, 'mention' from message;
      insert into permission_request(agent_id, kind, target, reason, channel_id, thread_root_id, created_at, expires_at)
        values ('00000000-0000-0000-0000-0000000000b1', 'tool', 'old', 'r', '00000000-0000-0000-0000-0000000000c1',
                '00000000-0000-0000-0001-000000000001', now() - interval '20 hours', now() + interval '4 hours');").await;
    let body = open_body(&pool, ME, true, false).await.unwrap();
    let items = body["items"].as_array().unwrap();
    assert_eq!((items.len(), &body["truncated"]), (200, &json!(true)));
    assert_eq!(items[199]["kind"], "permission", "순서는 그대로 최신순이다");
}

/// 물음·실패 글은 부분 색인(349)에서 나이로 출발한다 — 경계의 줄이 빠지거나 더 서지 않는지 하나씩 이름을 붙여 보고, 옛 판정과도 견준다.
#[tokio::test]
async fn cards_and_failures_come_from_the_index_without_losing_any() {
    let Some(pool) = pool().await else { return };
    exec(&pool, PEOPLE).await;
    // 글마다 뿌리가 따로다(실패 글이 이웃 때문에 풀리지 않게). `inb` 는 내 인박스 줄 수, `lag` 은 글보다 늦게 든 시간.
    exec(&pool, "
      create table k(name text primary key, id uuid default gen_random_uuid(), root uuid default gen_random_uuid(),
        ch text default 'c1', age interval, meta jsonb, gone boolean default false, inb int default 1, lag interval default '0', want boolean);
      insert into k(name, age, meta, want) values
        ('ask-new', '1 minute', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}}}', true),
        ('ask-just-in', '6 days 23 hours 50 minutes', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}}}', true),
        ('ask-just-out', '7 days 10 minutes', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}}}', false),
        ('ask-8d-in', '7 days 23 hours 50 minutes', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}}}', false),
        ('ask-8d-out', '8 days 10 minutes', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}}}', false),
        ('ask-to-me', '3 days', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"account\",\"accountId\":\"00000000-0000-0000-0000-0000000000a1\"}}}', true),
        ('ask-to-other', '3 days', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"account\",\"accountId\":\"00000000-0000-0000-0000-0000000000b2\"}}}', false),
        ('ask-answered', '3 days', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"},\"answeredWith\":\"y\"}}', false),
        ('ask-closed', '3 days', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"},\"closedAt\":\"2026-01-01T00:00:00Z\"}}', false),
        ('ask-null-answer', '3 days', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"},\"answeredWith\":null}}', true),
        ('merge-in', '23 hours 50 minutes', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}},\"mergeDenial\":{}}', true),
        ('merge-out', '24 hours 10 minutes', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}},\"mergeDenial\":{}}', false),
        ('fail-in', '6 days 23 hours 50 minutes', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}', true),
        ('fail-out', '7 days 10 minutes', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}', false),
        ('report', '1 day', '{\"kind\":\"report\"}', false);
      insert into k(name, age, meta, ch, gone, inb, lag, want) values
        ('ask-deleted', '1 day', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}}}', 'c1', true, 1, '0', false),
        ('fail-deleted', '1 day', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}', 'c1', true, 1, '0', false),
        ('ask-hidden', '1 day', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}}}', 'c2', false, 1, '0', false),
        ('ask-not-in-my-inbox', '1 day', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}}}', 'c1', false, 0, '0', false),
        ('fail-not-in-my-inbox', '1 day', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}', 'c1', false, 0, '0', false),
        ('ask-twice', '1 day', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}}}', 'c1', false, 2, '0', true),
        ('fail-twice', '1 day', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}', 'c1', false, 3, '0', true),
        ('ask-late-inbox', '6 days', '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"}}}', 'c1', false, 1, '5 days', true);
      insert into message(id, channel_id, author_id, body, kind, created_at)
        select root, ('00000000-0000-0000-0000-0000000000' || ch)::uuid, '00000000-0000-0000-0000-0000000000a1', 'root', 'user', now() - age - interval '1 hour' from k;
      insert into message(id, channel_id, thread_root_id, author_id, body, kind, meta, created_at, deleted_at)
        select id, ('00000000-0000-0000-0000-0000000000' || ch)::uuid, root, '00000000-0000-0000-0000-0000000000b1', name, 'user', meta, now() - age, case when gone then now() end from k;
      insert into inbox(account_id, message_id, reason, created_at, read_at)
        select '00000000-0000-0000-0000-0000000000a1', id, 'mention', now() - age + lag, now() from k, generate_series(1, inb);
      insert into inbox(account_id, message_id, reason) select '00000000-0000-0000-0000-0000000000b2', id, 'mention' from k where inb = 0;").await;
    let body = open_body(&pool, ME, true, true).await.unwrap();
    let mut got: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["messageId"].as_str().unwrap())
        .collect();
    got.sort_unstable();
    let want: Vec<(String, String)> =
        sqlx::query_as("select id::text, name from k where want order by id::text")
            .fetch_all(&pool)
            .await
            .unwrap();
    let ids: Vec<&str> = want.iter().map(|w| w.0.as_str()).collect();
    assert_eq!(got, ids, "{want:?}");
    assert_eq!(reduced(&body), sorted(reference(&pool, ME, true).await));

    // 보통 글이 많이 쌓이면 일반 계획에서도 부분 색인에서 출발한다(인박스의 글을 하나씩 읽지 않는다).
    exec(&pool, "
      insert into message(channel_id, thread_root_id, author_id, body, kind, created_at)
        select '00000000-0000-0000-0000-0000000000c1', root, '00000000-0000-0000-0000-0000000000b1', 'x', 'user', now() - random() * interval '6 days'
          from k, generate_series(1, 300);
      insert into inbox(account_id, message_id, reason, created_at) select '00000000-0000-0000-0000-0000000000a1', id, 'mention', created_at from message where body = 'x';
      analyze;").await;
    let mut c = pool.acquire().await.unwrap();
    for counts in [true, false] {
        let name = format!("open_{counts}");
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "set plan_cache_mode = force_generic_plan; prepare {name} as {}",
            harkroom_server::inbox_today::open_rows_sql(counts)
        )))
        .execute(&mut *c)
        .await
        .unwrap();
        let plan: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "explain execute {name}('{ME}', true)"
        )))
        .persistent(false)
        .fetch_all(&mut *c)
        .await
        .unwrap();
        let plan = plan.join("\n");
        assert!(plan.contains("message_ask_failure_created_idx"), "{plan}");
    }
}

/// 첫 글이 실패 글보다 뒤 차례(`seq`)여도 같은 판정이다 — 서버 알림 줄이면 막힌 줄이 남고, 그 에이전트의 보통 진행 글이면 내려간다.
/// 서버는 알림 줄을 답글로만 세운다. `fails` 가 첫 글과 답글을 따로 보므로 두 자리의 조건이 갈리지 않게 지킨다.
#[tokio::test]
async fn a_server_line_as_the_first_post_keeps_a_failure_listed() {
    let Some(pool) = pool().await else { return };
    exec(&pool, PEOPLE).await;
    exec(&pool, "
      insert into message(id, channel_id, author_id, body, kind, meta) values
        ('00000000-0000-0000-0001-000000000001', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0000-0000000000b1', 'l', 'progress',
         '{\"quietLine\":{\"minutes\":40,\"hidden\":true}}'),
        ('00000000-0000-0000-0001-000000000002', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0000-0000000000b1', 'l', 'progress',
         '{\"stuckResolved\":{\"cardId\":\"k\"}}'),
        ('00000000-0000-0000-0001-000000000003', '00000000-0000-0000-0000-0000000000c1', '00000000-0000-0000-0000-0000000000b1', 'l', 'progress', '{}');
      insert into message(channel_id, thread_root_id, author_id, body, kind, meta)
        select channel_id, id, author_id, 'f', 'user', '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}' from message order by id;
      insert into inbox(account_id, message_id, reason)
        select '00000000-0000-0000-0000-0000000000a1', id, 'mention' from message where thread_root_id is not null;
      update message set seq = default where thread_root_id is null;").await;
    let late: i64 = sqlx::query_scalar(
        "select count(*) from message f join message r on r.id = f.thread_root_id where r.seq > f.seq",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(late, 3, "첫 글이 실패 글보다 뒤여야 한다");
    let body = open_body(&pool, ME, true, false).await.unwrap();
    let mut roots: Vec<&str> = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "blocked")
        .map(|i| &i["threadRootId"].as_str().unwrap()[35..])
        .collect();
    roots.sort();
    assert_eq!(roots, ["1", "2"]);
}

/// 글이 많은 스레드에 실패가 여럿 섞인 모양 — 옛 판정과 같은 줄이 서고, 실패마다 스레드를 통째로 읽지 않는다.
#[tokio::test]
async fn long_threads_with_many_failures_match_and_stay_cheap() {
    let Some(pool) = pool().await else { return };
    exec(&pool, PEOPLE).await;
    // 스레드 60개 × 글 300개. 스레드마다 풀어 주는 글(진행·보고·같은 쓴 이)이 드문 정도가 달라, 안 풀린 실패와 풀린 실패가 섞인다.
    exec(&pool, "
      select setseed(0.11);
      create table t as select g, gen_random_uuid() as id,
             case when g % 10 = 0 then '00000000-0000-0000-0000-0000000000c2'::uuid else '00000000-0000-0000-0000-0000000000c1'::uuid end as ch
        from generate_series(1, 60) g;
      insert into message(id, channel_id, author_id, body, kind, created_at)
        select id, ch, '00000000-0000-0000-0000-0000000000a1', 'root', 'user', now() - interval '9 days' from t;
      create table x as select gen_random_uuid() as id, t.g, t.id as root, ch, n, now() - interval '8 days' + n * interval '38 minutes' as at,
             random() as k, random() as who, random() as d, random() as inb
        from t, generate_series(1, 300) n;
      insert into message(id, channel_id, thread_root_id, author_id, body, kind, meta, created_at, deleted_at)
        select id, ch, root,
               case when k < 0.1 and who < 0.5 then '00000000-0000-0000-0000-0000000000b1'::uuid
                    when k < 0.1 then '00000000-0000-0000-0000-0000000000b2'::uuid
                    when who < g * 0.0003 then '00000000-0000-0000-0000-0000000000b1'::uuid
                    else '00000000-0000-0000-0000-0000000000a1'::uuid end,
               repeat('m', 400), case when k > 1 - g * 0.0002 then 'progress' else 'user' end,
               case when k < 0.07 then '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\"}}'::jsonb
                    when k < 0.09 then '{\"kind\":\"failure\",\"failure\":{\"reason\":\"x\",\"code\":\"canceled\"}}'
                    when k < 0.1 then '{\"kind\":\"ask\",\"ask\":{\"to\":{\"kind\":\"human\"},\"answeredWith\":\"ok\"}}'
                    when k < 0.1 + g * 0.0001 then '{\"kind\":\"report\"}' else '{}' end,
               at, case when d < 0.05 then now() end
          from x order by at, g;
      insert into inbox(account_id, message_id, reason, created_at)
        select '00000000-0000-0000-0000-0000000000a1', id, 'mention', at from x where k < 0.1 and inb < 0.8 or g % 3 = 0 and inb < 0.02;
      insert into thread_status(root_id, status, emoji, updated_at)
        select id, (array['stuck', 'waiting', 'running', 'done'])[1 + g % 4], 'x', now() - interval '1 day' from t;
      analyze;").await;
    let want = sorted(reference(&pool, ME, true).await);
    let body = open_body(&pool, ME, true, true).await.unwrap();
    assert_eq!(body["truncated"], json!(false), "자르면 견줄 수 없다");
    assert_eq!(reduced(&body), want);
    let blocked = body["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["kind"] == "blocked" && !i["messageId"].is_null())
        .count();
    let all: i64 = sqlx::query_scalar(
        "select count(*) from message where meta->>'kind' = 'failure' and deleted_at is null and created_at > now() - interval '7 days'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(blocked > 10 && all > 800, "자료가 비었다: {blocked}/{all}");

    // 실패 글 수 × 스레드 길이만큼 읽으면 수십만 블록이 된다. 표 전체의 몇 배 안에 머물러야 한다.
    let mut c = pool.acquire().await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
        "set plan_cache_mode = force_generic_plan; prepare cheap as {}",
        harkroom_server::inbox_today::open_rows_sql(false)
    )))
    .execute(&mut *c)
    .await
    .unwrap();
    let plan: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "explain (analyze, buffers, format json) execute cheap('{ME}', true)"
    )))
    .persistent(false)
    .fetch_one(&mut *c)
    .await
    .unwrap();
    let top = &plan[0]["Plan"];
    let touched =
        top["Shared Hit Blocks"].as_i64().unwrap() + top["Shared Read Blocks"].as_i64().unwrap();
    assert!(touched < 20_000, "읽은 블록 {touched}: {plan}");
}
