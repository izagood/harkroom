use super::*;
use serde_json::json;
use std::fs;

const KEY: &str = "hkt_shell_fake0123456789abcdef";
const SECRET: &str = "fake \"mounted\"/secret+0123456789";

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn dir(tag: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("hk-late-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("work")).unwrap();
    fs::create_dir_all(d.join("other")).unwrap();
    Dir(d)
}
fn link() -> String {
    "L".repeat(32)
}
fn needles() -> Vec<String> {
    needles_of([KEY.as_bytes(), SECRET.as_bytes()])
}
/// 도구 출력 한 덩이 — 턴 열쇠·받아 쓴 비밀·이름표 붙은 링크 비밀.
fn leak() -> String {
    format!("{KEY}\n{SECRET}\n\"linkSecret\":\"{}\" 한글 끝", link())
}
fn leaks_in(p: &Path) -> bool {
    let mut n = needles();
    n.push(link());
    contains_any(p, &n).unwrap()
}
fn now_ms() -> i64 {
    i64::try_from(
        std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

fn uuid(n: u8) -> String {
    format!("00000000-0000-7000-8000-0000000000{n:02}")
}

/// codex 가 쓰는 모양 — 첫 줄 `session_meta`, 뒤에 도구 출력.
fn rollout(home: &Path, n: u8, cwd: &Path, at: &str, parent: Option<u8>) -> PathBuf {
    let d = home.join("sessions/2026/01/02");
    fs::create_dir_all(&d).unwrap();
    let p = d.join(format!("rollout-2026-01-02T00-00-00-{}.jsonl", uuid(n)));
    let source = match parent {
        Some(q) => json!({"subagent": {"thread_spawn": {"parent_thread_id": uuid(q)}}}),
        None => json!("cli"),
    };
    let meta = json!({"type": "session_meta", "payload": {"id": uuid(n), "timestamp": at, "cwd": cwd, "source": source}});
    let out = json!({"type": "response_item", "payload": {"type": "function_call_output", "output": leak()}});
    fs::write(&p, format!("{meta}\n{out}\n")).unwrap();
    p
}
fn codex_db(home: &Path, threads: &[u8]) -> PathBuf {
    let db = home.join("thread_history_1.sqlite");
    let c = Connection::open(&db).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode=WAL; CREATE TABLE thread_items (thread_id TEXT, item_id TEXT, item_json TEXT NOT NULL, PRIMARY KEY (thread_id, item_id));",
    )
    .unwrap();
    for t in threads {
        c.execute(
            "INSERT INTO thread_items VALUES (?1, 'i', ?2)",
            [uuid(*t), json!({"out": leak()}).to_string()],
        )
        .unwrap();
    }
    db
}
fn item(db: &Path, t: u8) -> String {
    Connection::open(db)
        .unwrap()
        .query_row(
            "SELECT item_json FROM thread_items WHERE thread_id = ?1",
            [uuid(t)],
            |r| r.get(0),
        )
        .unwrap()
}

/// 2026-01-02T00:00:10Z.
const SINCE: i64 = 1_767_312_010_000;
const BEFORE: &str = "2026-01-02T00:00:05.000Z";
const AFTER: &str = "2026-01-02T00:00:11.000Z";

fn codex_find(home: &Path, cwd: &Path, session_id: Option<&str>) -> Vec<LateRecord> {
    find(
        "k",
        AgentHarness::Codex,
        TranscriptHomes {
            codex_home: Some(home),
            ..TranscriptHomes::default()
        },
        TurnWindow {
            session_id,
            cwd: Some(cwd),
            since_ms: SINCE,
        },
    )
}

/// 첫 턴 — id 를 몰라도 이 턴의 rollout·하위 세션·sqlite 사본이 가려지고, 다른 폴더·앞서 있던 세션은 한 바이트도 안 바뀐다.
#[test]
fn codex_first_turn_masks_only_its_own_sessions() {
    let t = dir("codex1");
    let home = t.0.join("codex-home");
    let (work, other) = (t.0.join("work"), t.0.join("other"));
    let mine = rollout(&home, 1, &work, AFTER, None);
    let child = rollout(&home, 2, &other, AFTER, Some(1));
    let elsewhere = rollout(&home, 3, &other, AFTER, None);
    let older = rollout(&home, 4, &work, BEFORE, None);
    let db = codex_db(&home, &[1, 2, 3, 4]);
    let snap = home.join("shell_snapshots");
    fs::create_dir_all(&snap).unwrap();
    fs::create_dir_all(home.join("log/tui")).unwrap();
    let (snap_mine, snap_other) = (
        snap.join(format!("{}.17.sh", uuid(1))),
        snap.join(format!("{}.17.sh", uuid(3))),
    );
    let log = home.join("log/tui/a.log");
    for p in [&snap_mine, &snap_other, &log] {
        fs::write(p, leak()).unwrap();
    }
    let kept: Vec<_> = [&elsewhere, &older]
        .iter()
        .map(|p| fs::read(p).unwrap())
        .collect();
    let (len, other_row) = (fs::metadata(&mine).unwrap().len(), item(&db, 3));

    let records = codex_find(&home, &work, None);
    let tally = scrub("k", &records, &needles());
    assert_eq!(tally.failed, 0);
    assert!(!leaks_in(&mine) && !leaks_in(&child));
    assert!(!leaks_in(&snap_mine) && !leaks_in(&log));
    assert!(leaks_in(&snap_other), "다른 세션의 셸 기록은 그대로다");
    assert_eq!(
        fs::metadata(&mine).unwrap().len(),
        len,
        "바이트 자리가 그대로다"
    );
    let text = fs::read_to_string(&mine).unwrap();
    assert!(text.contains("한글 끝"));
    for l in text.lines() {
        serde_json::from_str::<Value>(l).unwrap();
    }
    assert_eq!(fs::read(&elsewhere).unwrap(), kept[0]);
    assert_eq!(fs::read(&older).unwrap(), kept[1]);
    for n in [1, 2] {
        let row = item(&db, n);
        assert!(!row.contains(KEY) && !row.contains(&link()) && !row.contains("mounted"));
        serde_json::from_str::<Value>(&row).unwrap();
    }
    assert_eq!(item(&db, 3), other_row);
}

/// 이어지는 턴 — 앞서 만든 세션이라도 id 로 찾아 rollout 과 sqlite 사본을 가린다.
#[test]
fn codex_resumed_turn_is_found_by_id() {
    let t = dir("codex2");
    let home = t.0.join("codex-home");
    let work = t.0.join("work");
    let mine = rollout(&home, 1, &work, BEFORE, None);
    let same_dir = rollout(&home, 2, &work, AFTER, None);
    let db = codex_db(&home, &[1]);
    assert_eq!(
        scrub("k", &codex_find(&home, &work, Some(&uuid(1))), &needles()).failed,
        0
    );
    assert!(!leaks_in(&mine) && !leaks_in(&db));
    assert!(
        leaks_in(&same_dir),
        "id 를 알면 같은 폴더의 다른 세션을 고치지 않는다"
    );
}

fn opencode_db(home: &Path, app: &str, since: i64, work: &Path, other: &Path) -> PathBuf {
    let data = home.join("data").join(app);
    fs::create_dir_all(data.join("tool-output")).unwrap();
    let db = data.join(format!("{app}.db"));
    let c = Connection::open(&db).unwrap();
    c.execute_batch(
        "PRAGMA journal_mode=WAL;
         CREATE TABLE session (id text PRIMARY KEY, parent_id text, directory text NOT NULL, title text NOT NULL, time_created integer NOT NULL);
         CREATE TABLE part (id text PRIMARY KEY, message_id text NOT NULL, session_id text NOT NULL, data text NOT NULL);
         CREATE TABLE event (id text PRIMARY KEY, aggregate_id text NOT NULL, seq integer NOT NULL, data text NOT NULL);
         CREATE TABLE project (id text PRIMARY KEY, name text);",
    )
    .unwrap();
    for (id, parent, dir, at) in [
        ("ses_mine", None, work, since + 5),
        ("ses_child", Some("ses_mine"), work, since + 6),
        ("ses_other", None, other, since + 5),
        ("ses_old", None, work, since - 60_000),
    ] {
        c.execute(
            "INSERT INTO session VALUES (?1, ?2, ?3, ?4, ?5)",
            rusqlite::params![id, parent, dir.to_str().unwrap(), format!("t {KEY}"), at],
        )
        .unwrap();
        let out = data.join("tool-output").join(format!("tool_{id}"));
        fs::write(&out, leak()).unwrap();
        // 도는 동안 같은 줄을 여러 번 고쳐 쓴다 — 옛 내용이 빈 자리에 남는다.
        let body = |s: String| json!({"output": s, "outputPath": out}).to_string();
        c.execute(
            "INSERT INTO part VALUES (?1, 'm', ?2, ?3)",
            [format!("p_{id}"), id.to_string(), body(leak())],
        )
        .unwrap();
        c.execute(
            "UPDATE part SET data = ?1 WHERE session_id = ?2",
            [body(leak().repeat(300)), id.to_string()],
        )
        .unwrap();
        c.execute(
            "UPDATE part SET data = ?1 WHERE session_id = ?2",
            [body(leak()), id.to_string()],
        )
        .unwrap();
        c.execute(
            "INSERT INTO event VALUES (?1, ?2, 1, ?3)",
            [format!("e_{id}"), id.to_string(), body(leak())],
        )
        .unwrap();
    }
    db
}
fn dump(db: &Path, id: &str) -> String {
    let c = Connection::open(db).unwrap();
    [
        "SELECT title FROM session WHERE id = ?1",
        "SELECT data FROM part WHERE session_id = ?1",
        "SELECT data FROM event WHERE aggregate_id = ?1",
    ]
    .iter()
    .map(|q| c.query_row(q, [id], |r| r.get::<_, String>(0)).unwrap())
    .collect::<Vec<_>>()
    .join("\n")
}
fn opencode_find(h: AgentHarness, home: &Path, cwd: &Path, since_ms: i64) -> Vec<LateRecord> {
    find(
        "k",
        h,
        TranscriptHomes {
            opencode_home: Some(home),
            ..TranscriptHomes::default()
        },
        TurnWindow {
            session_id: None,
            cwd: Some(cwd),
            since_ms,
        },
    )
}

/// opencode·kilo — 이 턴의 세션(과 하위 세션)의 모든 표와 도구 출력 파일이 가려지고 다른 세션은 그대로다. DB 는 멀쩡하다.
#[test]
fn opencode_turn_masks_only_its_own_rows_and_outputs() {
    for (h, app) in [
        (AgentHarness::Opencode, "opencode"),
        (AgentHarness::Kilo, "kilo"),
    ] {
        let t = dir(&format!("oc-{app}"));
        let (work, other) = (t.0.join("work"), t.0.join("other"));
        let since = now_ms();
        let db = opencode_db(&t.0, app, since, &work, &other);
        // 같은 홈의 다른 턴이 DB 를 열어 둔 채다.
        let live = Connection::open(&db).unwrap();
        live.query_row("SELECT count(*) FROM part", [], |_| Ok(()))
            .unwrap();
        let kept = [dump(&db, "ses_other"), dump(&db, "ses_old")];

        let tally = scrub("k", &opencode_find(h, &t.0, &work, since), &needles());
        assert_eq!(tally.failed, 0);
        let outs = db.parent().unwrap().join("tool-output");
        for id in ["ses_mine", "ses_child"] {
            let d = dump(&db, id);
            assert!(
                !d.contains(KEY) && !d.contains(&link()) && !d.contains("mounted"),
                "{app} {id}"
            );
            assert!(d.contains("한글 끝"));
            assert!(!leaks_in(&outs.join(format!("tool_{id}"))));
        }
        assert_eq!([dump(&db, "ses_other"), dump(&db, "ses_old")], kept);
        assert!(leaks_in(&outs.join("tool_ses_other")) && leaks_in(&outs.join("tool_ses_old")));
        let ok: String = live
            .query_row("PRAGMA integrity_check", [], |r| r.get(0))
            .unwrap();
        assert_eq!(ok, "ok");
    }
}

/// 줄을 고쳐도 옛 내용이 WAL·빈 자리에 남는다 — 파일 바이트에도 없어야 한다.
#[test]
fn opencode_leaves_nothing_in_free_space() {
    let t = dir("free");
    let (work, other) = (t.0.join("work"), t.0.join("other"));
    let since = now_ms();
    let db = opencode_db(&t.0, "opencode", since, &work, &other);
    Connection::open(&db)
        .unwrap()
        .execute_batch("DELETE FROM part WHERE session_id IN ('ses_other','ses_old'); DELETE FROM event WHERE aggregate_id IN ('ses_other','ses_old'); DELETE FROM session WHERE id IN ('ses_other','ses_old');")
        .unwrap();
    assert!(leaks_in(&db));
    scrub(
        "k",
        &opencode_find(AgentHarness::Opencode, &t.0, &work, since),
        &needles(),
    );
    assert!(!leaks_in(&db));
    let wal = db.with_extension("db-wal");
    assert!(!wal.exists() || !leaks_in(&wal));
}

/// 홈이 링크 아래에 있어도 가린다. DB 자신이 링크면 건드리지 않는다.
#[cfg(unix)]
#[test]
fn home_behind_a_symlink_works_but_a_linked_store_is_left_alone() {
    let t = dir("symlink");
    let (work, other) = (t.0.join("work"), t.0.join("other"));
    let since = now_ms();
    let real = t.0.join("real");
    let db = opencode_db(&real, "opencode", since, &work, &other);
    let linked = t.0.join("linked");
    std::os::unix::fs::symlink(&real, &linked).unwrap();
    let tally = scrub(
        "k",
        &opencode_find(AgentHarness::Opencode, &linked, &work, since),
        &needles(),
    );
    assert!(tally.replaced > 0 && tally.failed == 0);
    assert!(!dump(&db, "ses_mine").contains(KEY));

    let away = t.0.join("away").join("data").join("opencode");
    fs::create_dir_all(&away).unwrap();
    std::os::unix::fs::symlink(&db, away.join("opencode.db")).unwrap();
    assert!(opencode_find(AgentHarness::Opencode, &t.0.join("away"), &work, since).is_empty());
}

/// 읽을 수 없는 DB 는 조용히 넘기지 않고, 기록이 없는 홈은 만들지 않는다.
#[test]
fn broken_or_missing_stores_do_not_panic() {
    let t = dir("broken");
    let work = t.0.join("work");
    assert!(opencode_find(AgentHarness::Opencode, &t.0, &work, 1).is_empty());
    assert!(!t.0.join("data").exists());
    let home = t.0.join("codex-home");
    rollout(&home, 1, &work, AFTER, None);
    fs::write(
        home.join("thread_history_1.sqlite"),
        "not a database, just text",
    )
    .unwrap();
    let tally = scrub("k", &codex_find(&home, &work, None), &needles());
    assert_eq!(tally.failed, 1);
    assert!(tally.replaced > 0, "나머지는 가린다");
}

/// codex 진단 로그 표에는 세션 칸이 빈 줄이 섞인다 — 거기 적힌 이 턴의 값도 가리고, 다른 세션의 줄은 그대로 둔다.
#[test]
fn rows_without_a_session_are_masked() {
    let t = dir("null-scope");
    let home = t.0.join("codex-home");
    let work = t.0.join("work");
    rollout(&home, 1, &work, AFTER, None);
    let db = home.join("logs_2.sqlite");
    let c = Connection::open(&db).unwrap();
    c.execute_batch("PRAGMA journal_mode=WAL; CREATE TABLE logs (id INTEGER PRIMARY KEY, feedback_log_body TEXT, thread_id TEXT);")
        .unwrap();
    for id in [None, Some(uuid(1)), Some(uuid(3))] {
        c.execute(
            "INSERT INTO logs (feedback_log_body, thread_id) VALUES (?1, ?2)",
            rusqlite::params![leak(), id],
        )
        .unwrap();
    }
    let tally = scrub("k", &codex_find(&home, &work, None), &needles());
    assert_eq!(tally.failed, 0);
    let bodies: Vec<String> = c
        .prepare("SELECT feedback_log_body FROM logs ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for b in &bodies[..2] {
        assert!(!b.contains(KEY) && !b.contains(&link()) && !b.contains("mounted"));
        assert_eq!(b.len(), leak().len());
    }
    assert_eq!(bodies[2], leak());
}

/// 가린 두 줄이 UNIQUE 칸에서 같아져도 나머지는 가려지고, 남은 줄은 실패로 센다.
#[test]
fn a_constraint_only_skips_its_own_rows() {
    let t = dir("unique");
    let home = t.0.join("codex-home");
    let work = t.0.join("work");
    rollout(&home, 1, &work, AFTER, None);
    let db = codex_db(&home, &[1]);
    let c = Connection::open(&db).unwrap();
    c.execute_batch("CREATE TABLE tags (id INTEGER PRIMARY KEY, thread_id TEXT, tag TEXT UNIQUE);")
        .unwrap();
    let two = ["fake-secret-aaaaaaaa", "fake-secret-bbbbbbbb"];
    for v in two {
        c.execute(
            "INSERT INTO tags (thread_id, tag) VALUES (?1, ?2)",
            [&uuid(1), v],
        )
        .unwrap();
    }
    let all = merge_needles([needles(), two.map(String::from).to_vec()]);
    let tally = scrub("k", &codex_find(&home, &work, None), &all);
    assert_eq!(tally.failed, 1);
    assert!(!item(&db, 1).contains(KEY));
    let left: i64 = c
        .query_row(
            "SELECT count(*) FROM tags WHERE tag LIKE 'fake%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 1);
}

/// 읽기만 하는 연결 — 다른 연결이 쓰는 중이어도 커밋된 줄까지 읽고, 쓰지는 못한다.
#[test]
fn read_only_connection_reads_beside_a_writer() {
    for mode in ["WAL", "DELETE"] {
        let root = dir(&format!("ro-{mode}"));
        let db = root.0.join("a.db");
        let w = Connection::open(&db).unwrap();
        w.query_row(&format!("PRAGMA journal_mode={mode}"), [], |_| Ok(()))
            .unwrap();
        w.execute_batch("CREATE TABLE t (n integer); INSERT INTO t VALUES (1); BEGIN IMMEDIATE; INSERT INTO t VALUES (2);")
            .unwrap();
        let count = |c: &Connection| -> i64 {
            c.query_row("SELECT count(*) FROM t", [], |r| r.get(0))
                .unwrap()
        };
        let c = open_read_only(&db).unwrap();
        assert_eq!(count(&c), 1, "{mode}");
        assert!(c.execute("INSERT INTO t VALUES (3)", []).is_err());
        drop(c);
        w.execute_batch("COMMIT").unwrap();
        drop(w);
        // 쓰던 쪽이 닫혀 WAL 이 없어도 연다. 읽은 뒤에도 다시 쓸 수 있다.
        assert_eq!(count(&open_read_only(&db).unwrap()), 2, "{mode}");
        let again = open(&db).unwrap();
        again.execute("INSERT INTO t VALUES (3)", []).unwrap();
        assert_eq!(count(&again), 3, "{mode}");
        assert!(open_read_only(&root.0.join("none.db")).is_err());
        assert!(!root.0.join("none.db").exists());
    }
}
