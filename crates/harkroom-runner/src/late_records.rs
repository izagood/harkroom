//! 세션 id 를 **턴이 끝난 뒤에야** 아는 하네스(codex·opencode·kilo)의 기록 찾기와 가리기.
//!
//! - codex: `<home>/sessions/…/rollout-*.jsonl` 과, codex 가 같은 내용을 옮겨 적는 `<home>/*.sqlite`(`thread_id` 줄).
//!   셸 env 를 떠 둔 `<home>/shell_snapshots/<세션 id>.*` 도 이 세션의 것이다.
//! - opencode·kilo: `<home>/data/<앱>/*.db`(`session_id` 줄)와, 잘린 도구 출력을 통째로 두는 `<home>/data/<앱>/tool-output/`.
//! - 진단 로그(codex `<home>/log/`, opencode·kilo `<home>/data/<앱>/log/`)에도 답 글이 찍힌다. 세션 이름이 없어 이 시도 뒤에 쓰인
//!   것을 모두 본다 — 바꾸는 것은 이 턴의 값뿐이다.
//!
//! **이 턴의 세션만** 고친다. 세션 id 를 알면 그것, 모르면 이 턴의 작업 폴더에서 이 시도가 시작한 뒤 생긴 세션이다. 거기서
//! 갈라진 하위 세션(subagent)도 이 턴의 것이다. DB 에서 세션 칸이 빈 줄(codex 의 진단 로그 표)은 로그 파일처럼 다룬다.
//!
//! **같은 길이로 가린다**(`*` 를 그만큼). codex 는 rollout 의 바이트 자리를 sqlite 에 적어 두고 이어 쓴다 — 길이가 바뀌면 그
//! 자리가 어긋난다. 파일은 제자리에서 덮는다(rename 하면 아직 그 파일에 쓰는 프로세스의 줄을 잃는다).

use std::collections::BTreeSet;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use rusqlite::functions::FunctionFlags;
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{Connection, OpenFlags, params_from_iter};
use serde_json::Value;

use crate::adapter::{AgentHarness, discovers_session_id_after_turn, uses_xdg_home, xdg_app_for};
use crate::harness_records::{normalize_cwd, walk_rollout_files};
use crate::link_secrets::{labeled_file_needles, labeled_values};
use crate::poll_loop::parse_iso_offset_ms;
use crate::secret_scrub::{
    ScrubTally, contains_any, mask_bytes, mask_file_in_place, merge_needles, needles_of,
    visit_record_files,
};
use crate::turn_launch::TranscriptHomes;

/// 다른 프로세스(같은 홈의 다른 턴)가 DB 를 잡고 있을 때 기다리는 시한.
const BUSY: Duration = Duration::from_secs(5);
/// 지운 자리까지 비우려고 DB 를 통째로 다시 쓰는(VACUUM) 크기 상한 — 그동안 같은 홈의 다른 턴이 쓰지 못한다.
const VACUUM_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// rollout 첫 줄 상한.
const FIRST_LINE_MAX: u64 = 16 * 1024 * 1024;
/// 세션을 가리키는 칸 — opencode `session_id`·`aggregate_id`(event), codex `thread_id`.
const SCOPE_COLUMNS: [&str; 3] = ["session_id", "aggregate_id", "thread_id"];
/// 세션 자신의 표 — `id` 가 세션 id 다(opencode `session`, codex `threads`).
const SESSION_TABLES: [&str; 2] = ["session", "threads"];

/// 이 시도의 범위 — 세션 id 를 모를 때 이 턴의 세션을 고르는 재료.
#[derive(Clone, Copy, Debug)]
pub struct TurnWindow<'a> {
    pub session_id: Option<&'a str>,
    pub cwd: Option<&'a Path>,
    /// 하네스를 띄우기 전 시각.
    pub since_ms: i64,
}

/// 가릴 기록 하나.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LateRecord {
    File(PathBuf),
    Store {
        db: PathBuf,
        sessions: BTreeSet<String>,
        /// 이 세션이 가리키는 파일만 고를 도구 출력 폴더(opencode·kilo).
        tool_output: Option<PathBuf>,
    },
}

/// 이 하네스의 기록을 여기서 다루는가 — 아니면 [`crate::turn_launch::transcript_record_paths`] 의 길이다.
pub fn handles(harness: AgentHarness) -> bool {
    discovers_session_id_after_turn(harness).unwrap_or(false)
}

/// 이 턴의 기록들. 찾지 못한 까닭(오류)은 로그로 남긴다 — 조용히 안 가리는 일이 없게.
pub fn find(
    key: &str,
    harness: AgentHarness,
    homes: TranscriptHomes<'_>,
    turn: TurnWindow<'_>,
) -> Vec<LateRecord> {
    // 시작 시각이 없으면(하네스가 돌지 않은 시도) 볼 기록도 없다.
    if !handles(harness) || turn.since_ms <= 0 {
        return Vec::new();
    }
    let turn = TurnWindow {
        session_id: turn.session_id.filter(|s| !s.is_empty()),
        ..turn
    };
    if uses_xdg_home(harness) {
        let (Some(home), Some(app)) = (homes.opencode_home, xdg_app_for(harness)) else {
            return Vec::new();
        };
        let data = crate::opencode_home::opencode_dirs(home)
            .xdg_data_home
            .join(app.dir);
        let mut out: Vec<LateRecord> = files_with_ext(&data, "db")
            .into_iter()
            .filter_map(|db| match opencode_sessions(&db, turn) {
                Ok(sessions) if sessions.is_empty() => None,
                Ok(sessions) => Some(LateRecord::Store {
                    db,
                    sessions,
                    tool_output: Some(data.join("tool-output")),
                }),
                Err(e) => {
                    eprintln!(
                        "[lateRecords] {key}: {}: 세션을 찾지 못했다 — {}",
                        db.display(),
                        kind(&e)
                    );
                    None
                }
            })
            .collect();
        out.extend(logs_since(&data.join("log"), turn.since_ms));
        out
    } else {
        let Some(home) = homes.codex_home else {
            return Vec::new();
        };
        let (files, sessions) = codex_sessions(&crate::codex_home::codex_sessions_dir(home), turn);
        if sessions.is_empty() {
            return Vec::new();
        }
        let mut out: Vec<LateRecord> = files.into_iter().map(LateRecord::File).collect();
        out.extend(
            plain_files(&home.join("shell_snapshots"))
                .into_iter()
                .filter(|p| {
                    let name = p.file_name().unwrap_or_default().to_string_lossy();
                    name.split_once('.')
                        .is_some_and(|(id, _)| sessions.contains(id))
                })
                .map(LateRecord::File),
        );
        out.extend(logs_since(&home.join("log"), turn.since_ms));
        out.extend(
            files_with_ext(home, "sqlite")
                .into_iter()
                .map(|db| LateRecord::Store {
                    db,
                    sessions: sessions.clone(),
                    tool_output: None,
                }),
        );
        out
    }
}

/// 기록들에서 바늘과, 이름표와 함께 적힌 러너 링크 비밀을 가린다. 하나가 실패해도 나머지는 계속한다.
pub fn scrub(key: &str, records: &[LateRecord], needles: &[String]) -> ScrubTally {
    let mut total = ScrubTally::default();
    // 이름표 값은 모든 기록에서 먼저 모은다 — 한쪽에는 이름표가, 다른 쪽에는 값만 있을 수 있다.
    let mut found = Vec::new();
    let mut stores = Vec::new();
    for r in records {
        match r {
            LateRecord::File(p) => found.push(labeled_file_needles(p)),
            LateRecord::Store {
                db,
                sessions,
                tool_output,
            } => {
                let res = open(db).and_then(|c| {
                    let cols = scoped_columns(&c)?;
                    let (labeled, files) = read_store(&c, &cols, sessions, tool_output.as_deref())?;
                    found.push(labeled);
                    found.extend(files.iter().map(|f| labeled_file_needles(f)));
                    Ok((c, cols, files))
                });
                match res {
                    Ok(s) => stores.push((db, sessions, s)),
                    Err(e) => fail(key, db, &kind(&e), &mut total),
                }
            }
        }
    }
    found.push(needles.to_vec());
    let needles = merge_needles(found);
    if needles.is_empty() {
        return total;
    }
    let file = |p: &Path, total: &mut ScrubTally| match mask_file_in_place(p, &needles) {
        Ok(n) => total.replaced += n,
        Err(e) => fail(key, p, &format!("{:?}", e.kind()), total),
    };
    for r in records {
        if let LateRecord::File(p) = r {
            file(p, &mut total);
        }
    }
    for (db, sessions, (conn, cols, files)) in stores {
        for f in &files {
            file(f, &mut total);
        }
        match mask_store(key, conn, db, &cols, sessions, &needles) {
            Ok(t) => total += t,
            Err(e) => fail(key, db, &kind(&e), &mut total),
        }
    }
    if total.replaced > 0 {
        eprintln!(
            "[lateRecords] {key}: 기록에서 비밀 값 {}곳을 가렸다",
            total.replaced
        );
    }
    total
}

fn fail(key: &str, p: &Path, why: &str, total: &mut ScrubTally) {
    total.failed += 1;
    eprintln!(
        "[lateRecords] {key}: 기록 가리기 실패({}) — {why}",
        p.display()
    );
}

/// 오류의 종류만 — SQLite 오류 글에는 문장·값이 섞일 수 있다.
pub(crate) fn kind(e: &rusqlite::Error) -> String {
    match e.sqlite_error_code() {
        Some(c) => format!("{c:?}"),
        None => "sqlite".to_string(),
    }
}

/// `dir` 바로 아래의 일반 파일(심링크 아님), 이름순.
fn plain_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

fn files_with_ext(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut v = plain_files(dir);
    v.retain(|p| p.extension().is_some_and(|x| x == ext));
    v
}

/// `dir` 아래(하위 폴더 포함) 이 시도 뒤에 쓰인 파일.
fn logs_since(dir: &Path, since_ms: i64) -> Vec<LateRecord> {
    let mut out = Vec::new();
    visit_record_files(dir, &mut |p| {
        if touched_since(p, since_ms) {
            out.push(LateRecord::File(p.to_path_buf()));
        }
    });
    out
}

// ───────────────────────── 이 턴의 세션 ─────────────────────────

struct Rollout {
    path: PathBuf,
    id: String,
    parent: Option<String>,
    cwd: Option<String>,
    created_ms: Option<i64>,
}

fn read_rollout(path: PathBuf) -> Option<Rollout> {
    let f = std::fs::File::open(&path).ok()?;
    let mut line = Vec::new();
    BufReader::new(f.take(FIRST_LINE_MAX))
        .read_until(b'\n', &mut line)
        .ok()?;
    let v: Value = serde_json::from_slice(&line).ok()?;
    if v.get("type")?.as_str()? != "session_meta" {
        return None;
    }
    let p = v.get("payload")?;
    let text = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    let parent = text("parent_thread_id").or_else(|| {
        p.pointer("/source/subagent/thread_spawn/parent_thread_id")
            .and_then(Value::as_str)
            .map(str::to_string)
    });
    Some(Rollout {
        id: crate::harness_records::extract_filename_uuid(&path).or_else(|| text("id"))?,
        parent,
        cwd: text("cwd"),
        created_ms: text("timestamp").as_deref().and_then(parse_iso_offset_ms),
        path,
    })
}

fn codex_sessions(dir: &Path, turn: TurnWindow<'_>) -> (Vec<PathBuf>, BTreeSet<String>) {
    let cwd = turn.cwd.map(normalize_cwd);
    // 이 턴이 쓴 파일만 연다(하위 세션 포함) — 이어 쓰는 세션은 id 로 찾으니 시각과 무관하게 본다.
    let rollouts: Vec<Rollout> = walk_rollout_files(dir)
        .into_iter()
        .filter(|p| {
            touched_since(p, turn.since_ms)
                || (turn.session_id.is_some()
                    && crate::harness_records::extract_filename_uuid(p).as_deref()
                        == turn.session_id)
        })
        .filter_map(read_rollout)
        .collect();
    let mut ids: BTreeSet<String> = match turn.session_id {
        Some(id) => BTreeSet::from([id.to_string()]),
        None => rollouts
            .iter()
            .filter(|r| r.created_ms.is_some_and(|t| t >= turn.since_ms))
            .filter(|r| {
                cwd.is_some() && r.cwd.as_deref().map(|c| normalize_cwd(Path::new(c))) == cwd
            })
            .map(|r| r.id.clone())
            .collect(),
    };
    with_children(&mut ids, || {
        rollouts
            .iter()
            .filter_map(|r| Some((r.id.clone(), r.parent.clone()?)))
            .collect()
    });
    let files = rollouts
        .into_iter()
        .filter(|r| ids.contains(&r.id))
        .map(|r| r.path)
        .collect();
    (files, ids)
}

/// `(자식, 부모)` 줄을 따라 하위 세션을 더한다.
fn with_children(ids: &mut BTreeSet<String>, links: impl FnOnce() -> Vec<(String, String)>) {
    if ids.is_empty() {
        return;
    }
    let links = links();
    loop {
        let before = ids.len();
        for (child, parent) in &links {
            if ids.contains(parent) {
                ids.insert(child.clone());
            }
        }
        if ids.len() == before {
            return;
        }
    }
}

/// 파일 시각의 반올림 여유 2초. 시각을 못 읽으면 본다.
fn touched_since(p: &Path, since_ms: i64) -> bool {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .is_none_or(|t| t >= since_ms - 2000)
}

fn opencode_sessions(db: &Path, turn: TurnWindow<'_>) -> rusqlite::Result<BTreeSet<String>> {
    let c = open(db)?;
    let rows = c
        .prepare("SELECT id, parent_id, directory, time_created FROM session")?
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, Option<String>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let cwd = turn.cwd.map(normalize_cwd);
    let mut ids: BTreeSet<String> = rows
        .iter()
        .filter(|(id, _, dir, at)| match turn.session_id {
            Some(want) => id == want,
            None => *at >= turn.since_ms && cwd == Some(normalize_cwd(Path::new(dir))),
        })
        .map(|r| r.0.clone())
        .collect();
    with_children(&mut ids, || {
        rows.into_iter()
            .filter_map(|(id, parent, ..)| Some((id, parent?)))
            .collect()
    });
    Ok(ids)
}

// ───────────────────────── SQLite ─────────────────────────

fn open(db: &Path) -> rusqlite::Result<Connection> {
    let c = open_with(db, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    // 바꾼 옛 내용을 0 으로 덮는다(기본은 빈 자리에 남긴다).
    c.pragma_update(None, "secure_delete", true)?;
    Ok(c)
}

/// 읽기만 하는 연결.
pub(crate) fn open_read_only(db: &Path) -> rusqlite::Result<Connection> {
    open_with(db, OpenFlags::SQLITE_OPEN_READ_ONLY)
}

fn open_with(db: &Path, mode: OpenFlags) -> rusqlite::Result<Connection> {
    // 없는 파일을 만들지 않는다(CREATE 없음). 링크는 찾을 때 걸렀고 여기서도 따라가지 않는다.
    // NOFOLLOW 는 위쪽 폴더의 링크도 거절한다(macOS 의 `/tmp`·`/var`) — 폴더는 실경로로 푼다.
    #[cfg(unix)]
    let db = &match (db.parent().map(std::fs::canonicalize), db.file_name()) {
        (Some(Ok(dir)), Some(name)) => dir.join(name),
        _ => db.to_path_buf(),
    };
    let c = Connection::open_with_flags(
        db,
        mode | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    c.busy_timeout(BUSY)?;
    Ok(c)
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// 세션 칸이 있는 표 하나: 이름·세션 칸·볼 칸들.
struct Scoped {
    table: String,
    scope: String,
    columns: Vec<String>,
}

impl Scoped {
    /// 볼 줄 — 세션 `n` 개의 줄과, 어느 세션의 것도 아닌 줄(세션 칸이 NULL).
    fn rows(&self, n: usize) -> String {
        let scope = quoted(&self.scope);
        format!("({scope} IN ({}) OR {scope} IS NULL)", marks(n))
    }
}

/// 판마다 표가 달라 이름을 박지 않고 스키마에서 고른다. 기본 키·세션 칸·만들어지는 칸은 고치지 않는다.
fn scoped_columns(c: &Connection) -> rusqlite::Result<Vec<Scoped>> {
    let tables = c
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' AND sql NOT LIKE 'CREATE VIRTUAL%'")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Vec::new();
    for table in tables {
        let cols = c
            .prepare(&format!("PRAGMA table_info({})", quoted(&table)))?
            .query_map([], |r| Ok((r.get::<_, String>(1)?, r.get::<_, i64>(5)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let has = |n: &str| cols.iter().any(|(c, _)| c == n);
        let scope = if SESSION_TABLES.contains(&table.as_str()) && has("id") {
            "id"
        } else if let Some(s) = SCOPE_COLUMNS.iter().find(|s| has(s)) {
            s
        } else {
            continue;
        };
        out.push(Scoped {
            scope: scope.to_string(),
            columns: cols
                .iter()
                .filter(|(n, pk)| *pk == 0 && n != scope && !SCOPE_COLUMNS.contains(&n.as_str()))
                .map(|(n, _)| n.clone())
                .collect(),
            table,
        });
    }
    Ok(out)
}

fn marks(n: usize) -> String {
    vec!["?"; n].join(",")
}

fn bytes_of(v: ValueRef<'_>) -> &[u8] {
    match v {
        ValueRef::Text(b) | ValueRef::Blob(b) => b,
        _ => &[],
    }
}

/// 이 세션들의 줄에서 이름표 값의 바늘과, 줄이 이름을 대는 도구 출력 파일을 모은다.
fn read_store(
    c: &Connection,
    cols: &[Scoped],
    sessions: &BTreeSet<String>,
    tool_output: Option<&Path>,
) -> rusqlite::Result<(Vec<String>, Vec<PathBuf>)> {
    let outputs: Vec<(String, PathBuf)> = tool_output
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flat_map(|rd| rd.flatten())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
        .collect();
    let mut labeled = BTreeSet::new();
    let mut named = BTreeSet::new();
    for s in cols {
        for col in &s.columns {
            let mut q = c.prepare(&format!(
                "SELECT {} FROM {} WHERE {}",
                quoted(col),
                quoted(&s.table),
                s.rows(sessions.len())
            ))?;
            let mut rows = q.query(params_from_iter(sessions))?;
            while let Some(r) = rows.next()? {
                let b = bytes_of(r.get_ref(0)?);
                labeled_values(b, b.len(), &mut labeled);
                // 줄마다 파일 이름 전부를 찾지 않게 폴더 이름이 있는 줄만 본다.
                if !outputs.is_empty() && memchr::memmem::find(b, b"tool-output").is_some() {
                    named.extend(
                        outputs
                            .iter()
                            .filter(|(n, _)| memchr::memmem::find(b, n.as_bytes()).is_some())
                            .map(|(_, p)| p.clone()),
                    );
                }
            }
        }
    }
    Ok((
        needles_of(labeled.iter().map(Vec::as_slice)),
        named.into_iter().collect(),
    ))
}

fn mask_store(
    key: &str,
    mut c: Connection,
    db: &Path,
    cols: &[Scoped],
    sessions: &BTreeSet<String>,
    needles: &[String],
) -> rusqlite::Result<ScrubTally> {
    let own = needles.to_vec();
    // 바꿀 것이 없으면 NULL. 값의 형(글자·바이트)은 그대로 돌려준다.
    c.create_scalar_function(
        "hk_mask",
        1,
        FunctionFlags::SQLITE_UTF8
            | FunctionFlags::SQLITE_DETERMINISTIC
            | FunctionFlags::SQLITE_DIRECTONLY,
        move |ctx| {
            let v = ctx.get_raw(0);
            let mut b = bytes_of(v).to_vec();
            if mask_bytes(&mut b, &own) == 0 {
                return Ok(Sql::Null);
            }
            Ok(match v {
                ValueRef::Text(_) => match String::from_utf8(b) {
                    Ok(s) => Sql::Text(s),
                    Err(e) => Sql::Text(String::from_utf8_lossy(e.as_bytes()).into_owned()),
                },
                _ => Sql::Blob(b),
            })
        },
    )?;
    let (mut replaced, mut failed) = (0, 0);
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for s in cols {
        for col in &s.columns {
            let (table, col) = (quoted(&s.table), quoted(col));
            let rows = format!("{} AND hk_mask({col}) IS NOT NULL", s.rows(sessions.len()));
            // 제약(UNIQUE 등)에 걸리는 줄만 건너뛴다 — 한 줄 때문에 DB 전체가 되돌려지지 않게.
            replaced += tx.execute(
                &format!("UPDATE OR IGNORE {table} SET {col} = hk_mask({col}) WHERE {rows}"),
                params_from_iter(sessions),
            )?;
            let left: i64 = tx.query_row(
                &format!("SELECT count(*) FROM {table} WHERE {rows}"),
                params_from_iter(sessions),
                |r| r.get(0),
            )?;
            if left > 0 {
                failed += 1;
                eprintln!(
                    "[lateRecords] {key}: {}: {table}.{col} 의 {left}줄을 가리지 못했다(제약)",
                    db.display()
                );
            }
        }
    }
    tx.commit()?;
    // 옛 내용은 WAL 과 빈 자리에도 남는다. WAL 을 본 파일로 옮기고 비운 뒤, 그래도 남았으면 다시 쓴다.
    if !settle(&c, db, needles)? {
        let virtuals: i64 = c.query_row(
            "SELECT count(*) FROM sqlite_master WHERE sql LIKE 'CREATE VIRTUAL%'",
            [],
            |r| r.get(0),
        )?;
        let size = std::fs::metadata(db).map_or(u64::MAX, |m| m.len());
        // 이번에 바꾼 줄이 없으면 남은 것은 이 턴의 것이 아니다(다른 세션의 줄) — 턴마다 다시 쓰지 않는다.
        let clean = if replaced > 0 && virtuals == 0 && size <= VACUUM_MAX_BYTES {
            c.execute_batch("VACUUM")?;
            settle(&c, db, needles)?
        } else {
            false
        };
        if !clean {
            eprintln!(
                "[lateRecords] {key}: {}: 가린 뒤에도 값이 파일에 남아 있다(다른 세션의 줄이거나 비우지 못한 자리)",
                db.display()
            );
        }
    }
    Ok(ScrubTally { replaced, failed })
}

/// WAL 을 본 파일로 옮기고 비운다. 파일에 바늘이 하나도 없으면 `true`.
fn settle(c: &Connection, db: &Path, needles: &[String]) -> rusqlite::Result<bool> {
    // 다른 턴이 읽는 중이면 비우지 못할 수 있다(busy=1) — 그 연결이 닫히거나 다음 가리기가 비운다.
    c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
    let mut wal = db.as_os_str().to_owned();
    wal.push("-wal");
    let clean = |p: &Path| -> io::Result<bool> {
        match contains_any(p, needles) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            r => r,
        }
        .map(|hit| !hit)
    };
    Ok(clean(db).unwrap_or(false) && clean(Path::new(&wal)).unwrap_or(false))
}

#[cfg(test)]
#[path = "late_records_tests.rs"]
mod tests;
