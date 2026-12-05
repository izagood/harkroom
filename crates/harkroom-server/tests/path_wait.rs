//! F1e-2 그림자 — 「경로가 겹쳐 순서를 기다렸을 것」 판정(`core::path_wait`)을 실제 스키마에서 본다: 먼저 세워진 다른 담당의 열린
//! 의무와 겹칠 때만 걸리고, 앞 의무가 닫히면 풀리고, 다른 스레드·같은 담당·경로 없는 의무·윗줄(넘긴 쪽이 맡은 의무)은 걸지 않는다. SQL 의 겹침이 순수 함수
//! (`delegation_paths::overlaps`)와 같은 답을 내는지도 맞춘다. `HARKROOM_TEST_DATABASE_URL` 이 없으면 건너뛴다.
use harkroom_server::core::delegation_paths::overlaps;
use harkroom_server::core::path_wait::{Judged, Verdict, event, judge, verdict};
use sqlx::PgPool;

async fn one(pool: &PgPool, sql: &'static str, binds: &[&str]) -> String {
    let mut q = sqlx::query_scalar::<_, String>(sql);
    for b in binds {
        q = q.bind(*b);
    }
    q.fetch_one(pool).await.unwrap()
}

struct Env {
    pool: PgPool,
    human: String,
    ch: String,
}

impl Env {
    async fn agent(&self, handle: &str) -> String {
        one(
            &self.pool,
            "insert into account(handle, display_name, kind) values ($1, $1, 'agent') returning id::text",
            &[handle],
        )
        .await
    }

    async fn thread(&self) -> String {
        one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind) values ($1::uuid, $2::uuid, 'root', 'user') returning id::text",
            &[&self.ch, &self.human],
        )
        .await
    }

    /// 위임 하나 — `age_secs` 초 전에 세워진 것으로 적는다(순서를 시험이 정한다). 넘긴 쪽은 사람이다.
    async fn delegation(&self, root: &str, to: &str, paths: &[&str], age_secs: i32) -> String {
        let human = self.human.clone();
        self.delegation_from(root, &human, to, paths, age_secs)
            .await
    }

    /// 넘긴 쪽(`lead`)을 정해 세우는 위임 — 에이전트가 받은 일을 다시 넘긴 나무를 만든다.
    async fn delegation_from(
        &self,
        root: &str,
        lead: &str,
        to: &str,
        paths: &[&str],
        age_secs: i32,
    ) -> String {
        let msg = one(
            &self.pool,
            "insert into message(channel_id, author_id, body, kind, thread_root_id) \
             values ($1::uuid, $2::uuid, 'do', 'user', $3::uuid) returning id::text",
            &[&self.ch, &self.human, root],
        )
        .await;
        let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        let id: String = sqlx::query_scalar(
            "insert into team_delegation \
               (message_id, lead_account_id, channel_id, thread_root_id, deadline_at, kind, paths, created_at) \
             values ($1::uuid, $2::uuid, $3::uuid, $4::uuid, now() + interval '1 hour', 'delegate', $5::text[], \
                     now() - make_interval(secs => $6)) returning id::text",
        )
        .bind(&msg)
        .bind(lead)
        .bind(&self.ch)
        .bind(root)
        .bind(&paths)
        .bind(age_secs)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "insert into team_delegation_item(delegation_id, delegate_account_id) values ($1::uuid, $2::uuid)",
        )
        .bind(&id)
        .bind(to)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    async fn report(&self, delegation: &str) {
        sqlx::query(
            "update team_delegation_item set outcome = 'reported' where delegation_id = $1::uuid",
        )
        .bind(delegation)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn judged(&self, agent: &str, root: &str) -> Judged {
        judge(&self.pool, agent, root).await.unwrap()
    }
}

#[tokio::test]
async fn overlap_with_an_earlier_open_obligation_would_wait() {
    let Ok(url) = std::env::var("HARKROOM_TEST_DATABASE_URL") else {
        eprintln!("skip: HARKROOM_TEST_DATABASE_URL unset");
        return;
    };
    let pool = PgPool::connect(&url).await.unwrap();
    let human = one(
        &pool,
        "insert into account(handle, display_name, kind, login_id) values ('pw-h', 'pw-h', 'human', 'pw-h') returning id::text",
        &[],
    )
    .await;
    let ch = one(
        &pool,
        "insert into channel(name, kind, visibility, created_by) values ('pw-ch', 'standard', 'public', $1::uuid) returning id::text",
        &[&human],
    )
    .await;
    let e = Env { pool, human, ch };
    let (a, b, c) = (
        e.agent("pw-a").await,
        e.agent("pw-b").await,
        e.agent("pw-c").await,
    );
    let root = e.thread().await;

    // 먼저 선 a 의 일(폴더) ← 뒤에 선 b 의 일(그 아래 파일). b 는 기다렸을 것이고, 먼저 선 a 는 기다리지 않는다.
    let first = e.delegation(&root, &a, &["src/core", "a_b"], 300).await;
    let second = e.delegation(&root, &b, &["src/core/x.rs"], 200).await;
    let jb = e.judged(&b, &root).await;
    assert_eq!((jb.open, jb.waiting), (1, 1));
    assert_eq!(jb.blocker.as_deref(), Some(first.as_str()));
    assert_eq!(verdict(jb.open, jb.waiting), Verdict::WouldBlock);
    let ev = event(&jb, &b, &e.ch, &root).expect("recorded");
    assert_eq!(ev.ref_id.as_deref(), Some(first.as_str()));
    let ja = e.judged(&a, &root).await;
    assert!(event(&ja, &a, &e.ch, &root).is_none());
    assert_eq!((ja.open, ja.waiting, ja.blocker), (1, 0, None));

    // 마디 단위다 — 이름이 앞머리만 같은 폴더(`src/cor`·`src/core2`)와 `_` 가 든 이름(`a_b` ↔ `a/b`·`axb`)은 겹치지 않는다.
    let third = e
        .delegation(&root, &c, &["src/cor", "src/core2/y.rs", "a/b", "axb"], 100)
        .await;
    let jc = e.judged(&c, &root).await;
    assert_eq!((jc.open, jc.waiting, jc.blocker.clone()), (1, 0, None));
    for (x, y) in [
        ("src/core", "src/cor"),
        ("src/core", "src/core2/y.rs"),
        ("a_b", "a/b"),
        ("a_b", "axb"),
    ] {
        assert!(!overlaps(x, y), "{x} {y}");
    }
    assert!(overlaps("src/core", "src/core/x.rs"));

    // b 에게 경로 없는 열린 의무가 하나 더 있으면 일부만 겹친다 — 지나갔을 것이다.
    let plain = e.delegation(&root, &b, &[], 50).await;
    let jb = e.judged(&b, &root).await;
    assert_eq!((jb.open, jb.waiting), (2, 1));
    assert_eq!(verdict(jb.open, jb.waiting), Verdict::Partial);
    e.report(&plain).await;

    // 같은 담당이 먼저 받은 겹치는 의무는 걸지 않는다(같은 에이전트의 같은 스레드는 원래 턴 하나다).
    // 뒤에 선 c 의 새 의무는 앞선 a·b 둘과 겹치고, 가장 먼저 선 a 의 위임이 막은 것으로 적힌다.
    let own = e.delegation(&root, &b, &["src/core/x.rs"], 40).await;
    let jb = e.judged(&b, &root).await;
    assert_eq!((jb.open, jb.waiting), (2, 2));
    assert_eq!(jb.blocker.as_deref(), Some(first.as_str()));
    e.report(&own).await;
    e.report(&third).await;
    let fourth = e.delegation(&root, &c, &["src"], 30).await;
    let jc = e.judged(&c, &root).await;
    assert_eq!((jc.open, jc.waiting), (1, 1));
    assert_eq!(jc.blocker.as_deref(), Some(first.as_str()));

    // 다른 스레드의 같은 경로는 보지 않는다.
    let elsewhere = e.thread().await;
    e.delegation(&elsewhere, &a, &["src"], 500).await;
    e.delegation(&elsewhere, &b, &["docs"], 10).await;
    let jb = e.judged(&b, &elsewhere).await;
    assert_eq!((jb.open, jb.waiting, jb.blocker), (1, 0, None));

    // 앞 의무가 닫히면(보고됨) 풀린다 — a 가 닫히면 b 는 풀리고, c 는 아직 열린 b 에 걸린다.
    e.report(&first).await;
    let jb = e.judged(&b, &root).await;
    assert_eq!((jb.open, jb.waiting, jb.blocker), (1, 0, None));
    let jc = e.judged(&c, &root).await;
    assert_eq!((jc.open, jc.waiting), (1, 1));
    assert_eq!(jc.blocker.as_deref(), Some(second.as_str()));
    e.report(&second).await;
    let jc = e.judged(&c, &root).await;
    assert_eq!((jc.open, jc.waiting, jc.blocker), (1, 0, None));
    let _ = fourth;

    // 열린 의무가 없는 에이전트 — 0건, 적지 않는다.
    let ja = e.judged(&a, &root).await;
    assert_eq!((ja.open, ja.waiting, ja.blocker), (0, 0, None));

    // 나무 — 사람 → 부모(p, 폴더) → 조각 x·y(그 아래 같은 파일)·z(다른 폴더). 윗줄(부모의 의무)은 「먼저 선 의무」로 세지 않는다:
    // 부모는 조각의 결말을 기다리는 중이라, 그것까지 세면 위와 아래가 서로를 기다린다. 걸리는 것은 곁가지끼리뿐이다.
    let (p, x, y, z) = (
        e.agent("pw-p").await,
        e.agent("pw-x").await,
        e.agent("pw-y").await,
        e.agent("pw-z").await,
    );
    let tree = e.thread().await;
    let parent = e.delegation(&tree, &p, &["qa/shared"], 400).await;
    let piece_x = e
        .delegation_from(&tree, &p, &x, &["qa/shared/a.txt"], 300)
        .await;
    let piece_y = e
        .delegation_from(&tree, &p, &y, &["qa/shared/a.txt"], 200)
        .await;
    e.delegation_from(&tree, &p, &z, &["qa/other"], 100).await;
    // x: 먼저 선 것은 부모뿐 — 안 막힌다.
    let jx = e.judged(&x, &tree).await;
    assert!(event(&jx, &x, &e.ch, &tree).is_none());
    assert_eq!((jx.open, jx.waiting, jx.blocker), (1, 0, None));
    // y: 부모가 아니라 먼저 선 곁가지 x 에 걸린다.
    let jy = e.judged(&y, &tree).await;
    assert_eq!((jy.open, jy.waiting), (1, 1));
    assert_eq!(jy.blocker.as_deref(), Some(piece_x.as_str()));
    assert_eq!(verdict(jy.open, jy.waiting), Verdict::WouldBlock);
    // z: 경로가 다르다 — 안 막힌다. 부모 자신도 안 막힌다.
    let jz = e.judged(&z, &tree).await;
    assert_eq!((jz.open, jz.waiting, jz.blocker), (1, 0, None));
    let jp = e.judged(&p, &tree).await;
    assert_eq!((jp.open, jp.waiting, jp.blocker), (1, 0, None));

    // 두 층 아래 — y 가 다시 넘긴 조각 w 에게는 y 의 의무도, 그 위 부모의 의무도 윗줄이다. 곁가지 x 만 남는다.
    let w = e.agent("pw-w").await;
    e.delegation_from(&tree, &y, &w, &["qa/shared/a.txt"], 50)
        .await;
    let jw = e.judged(&w, &tree).await;
    assert_eq!((jw.open, jw.waiting), (1, 1));
    assert_eq!(jw.blocker.as_deref(), Some(piece_x.as_str()));
    // x 가 닫히면 y·w 둘 다 풀린다(남은 겹침은 윗줄뿐이다).
    e.report(&piece_x).await;
    let jy = e.judged(&y, &tree).await;
    assert_eq!((jy.open, jy.waiting, jy.blocker), (1, 0, None));
    let jw = e.judged(&w, &tree).await;
    assert_eq!((jw.open, jw.waiting, jw.blocker), (1, 0, None));

    // 윗줄이 아닌 줄기는 그대로 센다 — 사람이 다른 담당(c)에게 먼저 맡긴 같은 폴더의 일은 조각 y 를 막는다.
    // 부모(p)는 그 일보다 먼저 섰으므로 안 막힌다.
    let other = e.delegation(&tree, &c, &["qa/shared"], 350).await;
    let jy = e.judged(&y, &tree).await;
    assert_eq!((jy.open, jy.waiting), (1, 1));
    assert_eq!(jy.blocker.as_deref(), Some(other.as_str()));
    let jp = e.judged(&p, &tree).await;
    assert_eq!((jp.open, jp.waiting, jp.blocker), (1, 0, None));

    // 서로 넘긴 고리(p → y, y → p)도 끝난다 — 같은 계정을 다시 밟지 않는다. p 가 y 에게서 받은 뒤 의무는 y 줄(윗줄)에 안 걸리고,
    // 윗줄이 아닌 c 의 일에만 걸린다.
    let back = e
        .delegation_from(&tree, &y, &p, &["qa/shared/a.txt"], 20)
        .await;
    let jp = e.judged(&p, &tree).await;
    assert_eq!((jp.open, jp.waiting), (2, 1));
    assert_eq!(jp.blocker.as_deref(), Some(other.as_str()));
    let _ = (parent, piece_y, back);
}
