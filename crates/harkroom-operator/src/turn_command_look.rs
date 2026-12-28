//! 되돌리기 어려운 명령의 기록 `command.look` — Claude 의 PreToolUse hook(`hook look`)이 셸 명령마다 한 번 묻는다. **적기만** 한다.
//!
//! 흐름: ① hook 소켓만 ② 턴 임대 ③ 서버의 표(`GET /agent/undo-table`) ④ [`harkroom_proto::hard_to_undo::judge`] ⑤ 답과 걸린 줄의
//! 이름만 서버로(`POST /agent/command-looks`).
//!
//! - hook 에 돌려주는 것은 언제나 `{"seen": …}` 뿐이다. 명령을 막거나 묻거나 허락하지 않고, 어디서 실패해도 명령은 그대로 실행된다.
//! - **명령의 글자·폴더·이름은 이 프로세스 밖으로 나가지 않는다.** 서버로 가는 것은 [`body`] 의 칸뿐이고, 로그에도 싣지 않는다.
//! - 표를 받기 전(오퍼레이터가 막 떴을 때)의 명령은 적지 않는다 — 명령이 네트워크를 기다리지 않게, 표는 뒤에서 받는다.
//! - [`Scene`] 에는 이 프로세스가 파일 시스템에서 본 것만 넣는다. 만든 폴더는 [`born_in_turn`] 이 가린다. 시험용 DB·컨테이너(`trial`)는
//!   확인할 길이 아직 없어 비워 둔다 — 그래서 그 대상의 줄은 실제보다 많이 걸린다.
use crate::turn_leases::TurnLease;
use crate::turn_peek::{tool_call, tool_result};
use crate::turn_uploads::is_agent_turn_workspace;
use harkroom_proto::hard_to_undo::{Answer, Repo, Scene, Table, Verdict, Why, judge};
use harkroom_proto::p1::{RunnerLinkKind, RunnerLinkRequest, RunnerLinkResponse};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

pub const COMMAND_LOOK_TOOL: &str = "command.look";
/// 이 앱이 읽는 표의 판. 서버에 그 판이 없으면 아무것도 적지 않는다.
pub const TABLE_PATH: &str = "/agent/undo-table?version=1";
pub const LOOKS_PATH: &str = "/agent/command-looks";

/// 받은 표를 이만큼 쓰고 다시 받는다(그동안은 옛 표를 쓴다).
const TABLE_TTL: Duration = Duration::from_secs(600);
/// 받지 못했으면 이만큼 뒤에 다시 받는다.
const TABLE_RETRY: Duration = Duration::from_secs(60);
/// 한 폴더를 훑는 상한 — 넘으면 이 턴이 만든 것으로 치지 않는다.
const WALK_MAX: usize = 20_000;
const WALK_TIME: Duration = Duration::from_millis(300);
/// 한꺼번에 떠 있는 전송. 넘으면 그 명령은 적지 않는다.
const SENDING_MAX: usize = 16;
/// 한 명령에서 싣는 줄 이름의 상한(서버와 같은 값).
const RULES_MAX: usize = 16;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// 서버에서 받은 표 하나.
#[derive(Clone)]
enum Got {
    /// 서버가 표를 주었다. 읽지 못한 표는 `None` 이고, 판정은 모두 묻는 쪽이 된다.
    Table(Option<Arc<Table>>),
    /// 옛 서버이거나 기록이 꺼졌다.
    Off,
}

struct Slot {
    got: Option<Got>,
    next: Instant,
    fetching: bool,
}

/// 서버(주소)마다의 표와, 떠 있는 전송 수.
#[derive(Default)]
pub struct Looks {
    tables: Mutex<HashMap<String, Slot>>,
    sending: AtomicUsize,
}

impl Looks {
    /// 이 프로세스의 것 하나.
    pub fn process() -> &'static Arc<Looks> {
        static L: OnceLock<Arc<Looks>> = OnceLock::new();
        L.get_or_init(Arc::default)
    }

    /// 지금 쓸 표. 없거나 낡았으면 `true` 를 같이 준다 — 부르는 쪽이 뒤에서 받아 [`Looks::store`] 한다.
    fn table(&self, server: &str) -> (Option<Got>, bool) {
        let mut t = lock(&self.tables);
        let slot = t.entry(server.to_owned()).or_insert_with(|| Slot {
            got: None,
            next: Instant::now(),
            fetching: false,
        });
        let fetch = !slot.fetching && slot.next <= Instant::now();
        slot.fetching |= fetch;
        (slot.got.clone(), fetch)
    }

    fn store(&self, server: &str, answer: Result<(u16, String), String>) {
        let (got, wait) = match answer {
            Ok((200, text)) => {
                let table = Table::parse(&text)
                    .inspect_err(|_| eprintln!("command.look: 받은 표를 읽지 못했다"))
                    .ok();
                (Some(Got::Table(table.map(Arc::new))), TABLE_TTL)
            }
            Ok((404, _)) => (Some(Got::Off), TABLE_TTL),
            _ => (None, TABLE_RETRY),
        };
        let mut t = lock(&self.tables);
        if let Some(slot) = t.get_mut(server) {
            slot.fetching = false;
            slot.next = Instant::now() + wait;
            if got.is_some() {
                slot.got = got;
            }
        }
    }
}

/// 서버로 한 번 — (메서드, 경로, 본문) → (상태, 본문). 에이전트 자격은 부르는 쪽이 싣는다.
pub type Send1 =
    Arc<dyn Fn(&str, &str, Option<String>) -> Result<(u16, String), String> + Send + Sync>;

/// 표를 뒤에서 받는다. 스레드를 못 띄우면 다음에 다시 한다.
fn refresh(looks: &Arc<Looks>, server: &str, send: &Send1) {
    let (l, url, send) = (Arc::clone(looks), server.to_owned(), Arc::clone(send));
    let up = std::thread::Builder::new()
        .name("undo-table".into())
        .spawn(move || l.store(&url, send("GET", TABLE_PATH, None)));
    if up.is_err() {
        looks.store(server, Err("spawn".into()));
    }
}

/// 떠 있는 전송 하나의 자리 — 어떻게 끝나도 돌려놓는다.
struct Sending(Arc<Looks>);
impl Drop for Sending {
    fn drop(&mut self) {
        self.0.sending.fetch_sub(1, Ordering::Relaxed);
    }
}

/// 뒤에서 보낸다. 실패한 줄은 버린다.
fn post(looks: &Arc<Looks>, send: &Send1, body: String) -> bool {
    let before = looks.sending.fetch_add(1, Ordering::Relaxed);
    let seat = Sending(Arc::clone(looks));
    if before >= SENDING_MAX {
        return false;
    }
    let send = Arc::clone(send);
    std::thread::Builder::new()
        .name("command-look".into())
        .spawn(move || {
            let _seat = seat;
            let _ = send("POST", LOOKS_PATH, Some(body));
        })
        .is_ok()
}

/// 마지막 이름은 끝에 `/` 가 있을 때만 푼다 — [`Scene::resolve`] 의 약속.
fn resolve(path: &str) -> Option<String> {
    let whole = |p: &Path| Some(std::fs::canonicalize(p).ok()?.to_str()?.to_owned());
    let p = Path::new(path);
    if !p.is_absolute() {
        return None;
    }
    // `Path` 는 끝의 `/.` 를 접어 버린다 — 글자로 본다.
    let last = path.rsplit('/').next().unwrap_or_default();
    if matches!(last, "" | "." | "..") {
        return whole(p);
    }
    let dir = whole(p.parent()?)?;
    Some(format!("{}/{last}", dir.trim_end_matches('/')))
}

/// 그 폴더가 든 git 작업 폴더의 꼭대기.
fn root(dir: &str) -> Option<String> {
    Path::new(dir)
        .ancestors()
        .find(|d| std::fs::symlink_metadata(d.join(".git")).is_ok())
        .and_then(|d| d.to_str().map(str::to_owned))
}

/// 그 폴더가 든 이 에이전트의 턴 작업 폴더(심링크를 푼 것).
fn workspace_of(cwd: &str, agent_id: &str) -> Option<PathBuf> {
    let real = std::fs::canonicalize(cwd).ok()?;
    real.ancestors()
        .find(|d| is_agent_turn_workspace(d, agent_id))
        .map(Path::to_path_buf)
}

#[cfg(unix)]
fn links(m: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::nlink(m)
}
#[cfg(not(unix))]
fn links(_: &std::fs::Metadata) -> u64 {
    1
}

/// `path` 와 그 아래가 모두 `since` 뒤에 생겼나. 같은 파일 시스템에서 옮겨 온 것은 생긴 때가 옛것이라 여기서 걸린다.
/// 다른 이름이 남아 있는 파일(하드 링크)은 지워도 내용이 남으니 보지 않는다. 다 보지 못하면 거짓이다.
fn born_in_turn(path: &Path, since: SystemTime) -> bool {
    let start = Instant::now();
    let mut left = WALK_MAX;
    let mut todo = vec![path.to_path_buf()];
    while let Some(p) = todo.pop() {
        if left == 0 || start.elapsed() > WALK_TIME {
            return false;
        }
        left -= 1;
        let Ok(m) = std::fs::symlink_metadata(&p) else {
            return false;
        };
        let shared = m.is_file() && links(&m) > 1;
        if !shared && !m.created().is_ok_and(|at| at >= since) {
            return false;
        }
        if m.is_dir() {
            let Ok(entries) = std::fs::read_dir(&p) else {
                return false;
            };
            for e in entries {
                match e {
                    // 훑을 것이 상한을 넘으면 다 모으지 않는다.
                    Ok(e) if todo.len() < left => todo.push(e.path()),
                    _ => return false,
                }
            }
        }
    }
    true
}

/// 판정이 물은 자리들 가운데 이 턴이 만든 것. 작업 폴더 안만 보고, 없는 이름이면 그것이 들어갈 폴더를 본다.
fn made(asked: &HashSet<String>, workspace: &Path, since: SystemTime) -> Vec<String> {
    asked
        .iter()
        .filter_map(|p| {
            let p = Path::new(p);
            let real = p
                .ancestors()
                .find(|d| std::fs::symlink_metadata(d).is_ok())?;
            let inside = real != workspace && real.starts_with(workspace);
            (inside && born_in_turn(real, since))
                .then(|| real.to_str().map(str::to_owned))
                .flatten()
        })
        .collect()
}

/// 판정과, 만든 폴더라서 묻지 않게 됐는가.
pub struct Look {
    pub verdict: Verdict,
    pub spared: bool,
}

/// 명령 한 줄을 본다. 폴더를 훑는 일은 묻게 된 명령에만 한다.
pub fn look(
    table: Option<&Table>,
    line: &str,
    cwd: Option<&str>,
    agent_id: &str,
    since: Option<SystemTime>,
    ours: &dyn Fn(&str) -> bool,
) -> Look {
    let asked = RefCell::new(HashSet::new());
    let see = |p: &str| {
        let real = resolve(p)?;
        asked.borrow_mut().insert(real.clone());
        Some(real)
    };
    // 공개인지는 여기서 모른다 — 머지를 맡은 저장소면 우리 것인 공개 저장소로, 그 밖은 모름으로 둔다(둘 다 묻는 쪽이다).
    let repo = |named: Option<&str>| match named {
        Some(r) if crate::merge::is_repo(r) && ours(r) => Repo::OwnPublic,
        _ => Repo::Unknown,
    };
    let run = |made: &[String]| {
        judge(
            table,
            line,
            &Scene {
                cwd,
                made,
                trial: &[],
                facts: &[],
                repo: &repo,
                resolve: &see,
                root: &|d| {
                    let top = root(d)?;
                    asked.borrow_mut().insert(top.clone());
                    Some(top)
                },
            },
        )
    };
    let first = run(&[]);
    let spare = |v: &Verdict| -> Option<Verdict> {
        if v.answer != Answer::Ask {
            return None;
        }
        let ws = workspace_of(cwd?, agent_id)?;
        let found = asked.borrow().clone();
        let made = made(&found, &ws, since?);
        (!made.is_empty()).then(|| run(&made))
    };
    match spare(&first) {
        Some(verdict) => Look {
            spared: verdict.hits.len() < first.hits.len(),
            verdict,
        },
        None => Look {
            verdict: first,
            spared: false,
        },
    }
}

fn answer_name(a: Answer) -> &'static str {
    match a {
        Answer::Clear => "clear",
        Answer::Unread => "unread",
        Answer::Ask => "ask",
    }
}

fn why_name(w: Why) -> &'static str {
    match w {
        Why::NoTable => "no_table",
        Why::Listed => "listed",
        Why::Undecided => "undecided",
        Why::DangerWord => "danger_word",
        Why::TooMuch => "too_much",
    }
}

/// 서버로 보내는 것 전부. 명령에서 온 글자는 하나도 없다 — 줄 이름은 서버가 준 표의 것이다.
fn body(lease: &TurnLease, l: &Look, took: Duration) -> Value {
    let mut rules: Vec<&str> = l.verdict.hits.iter().map(|h| h.id.as_str()).collect();
    rules.sort_unstable();
    rules.dedup();
    rules.truncate(RULES_MAX);
    json!({
        "leaseId": lease.lease_id,
        "token": lease.token,
        "answer": answer_name(l.verdict.answer),
        "why": l.verdict.why.map(why_name),
        "rules": rules,
        "spared": l.spared,
        "micros": u64::try_from(took.as_micros()).unwrap_or(u64::MAX).min(60_000_000),
    })
}

fn is_look(req: &RunnerLinkRequest) -> bool {
    matches!(req, RunnerLinkRequest::McpRequest { payload, .. }
        if tool_call(payload).and_then(|c| c.pointer("/params/name")).and_then(Value::as_str) == Some(COMMAND_LOOK_TOOL))
}

/// 부르는 턴 — 링크가 확인한 값만.
pub struct Turn<'a> {
    pub agent_id: &'a str,
    pub lease: Option<&'a TurnLease>,
    /// 이 턴의 임대를 처음 받은 때.
    pub since: Option<SystemTime>,
    /// 서버 주소 — 표를 서버마다 따로 둔다.
    pub server: &'a str,
}

/// `command.look` 이면 답하고 아니면 `None`.
pub fn maybe_handle(
    looks: &Arc<Looks>,
    req: &RunnerLinkRequest,
    kind: RunnerLinkKind,
    turn: &Turn<'_>,
    ours: &dyn Fn(&str) -> bool,
    send: &dyn Fn() -> Send1,
) -> Option<RunnerLinkResponse> {
    if !is_look(req) {
        return None;
    }
    let RunnerLinkRequest::McpRequest { id, payload, .. } = req else {
        return None;
    };
    let seen = kind == RunnerLinkKind::Hook
        && std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run(looks, payload, turn, ours, &send())
        }))
        .unwrap_or(false);
    let rpc = payload.get("id").cloned().unwrap_or(Value::Null);
    Some(RunnerLinkResponse::McpResponse {
        id: id.clone(),
        messages: vec![tool_result(rpc, &json!({ "seen": seen }))],
    })
}

fn run(
    looks: &Arc<Looks>,
    payload: &Value,
    turn: &Turn<'_>,
    ours: &dyn Fn(&str) -> bool,
    send: &Send1,
) -> bool {
    let arg = |k: &str| {
        payload
            .pointer("/params/arguments")
            .and_then(|a| a.get(k))
            .and_then(Value::as_str)
    };
    let (Some(line), Some(lease)) = (
        arg("command").filter(|c| !c.trim().is_empty()),
        turn.lease.filter(|l| l.agent_id == turn.agent_id),
    ) else {
        return false;
    };
    let (got, fetch) = looks.table(turn.server);
    if fetch {
        refresh(looks, turn.server, send);
    }
    let Some(Got::Table(table)) = got else {
        return false;
    };
    let t = Instant::now();
    let l = look(
        table.as_deref(),
        line,
        arg("cwd"),
        turn.agent_id,
        turn.since,
        ours,
    );
    post(looks, send, body(lease, &l, t.elapsed()).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};

    const AGENT: &str = "a1";
    const TABLE: &str = include_str!("../../harkroom-server/src/core/hard_to_undo.json");
    const SECRET: &str = "s3cr3t-value";

    fn table() -> Table {
        Table::parse(TABLE).unwrap()
    }

    /// 시험마다 다른, 이 에이전트의 턴 작업 폴더.
    fn workspace(tag: &str) -> PathBuf {
        let d = std::env::temp_dir()
            .join(format!("hkr-look-{tag}-{}", std::process::id()))
            .join(AGENT)
            .join("workspaces")
            .join("harkroom-t");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::canonicalize(d).unwrap()
    }

    fn at(ws: &Path, line: &str, since: SystemTime) -> Look {
        let t = table();
        look(Some(&t), line, ws.to_str(), AGENT, Some(since), &|_| false)
    }

    /// 파일의 생긴 때는 시계보다 조금 거칠다 — 앞뒤로 틈을 둔다.
    fn tick() -> SystemTime {
        std::thread::sleep(Duration::from_millis(50));
        let now = SystemTime::now();
        std::thread::sleep(Duration::from_millis(50));
        now
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_made_in_this_turn_is_spared_and_an_older_one_is_not() {
        let ws = workspace("made");
        std::fs::create_dir_all(ws.join("old/new-later")).unwrap();
        std::fs::write(ws.join("keep"), "x").unwrap();
        let since = tick();
        std::fs::create_dir_all(ws.join("new/deep")).unwrap();
        std::fs::write(ws.join("new/deep/f"), "x").unwrap();
        std::fs::create_dir(ws.join("old/fresh")).unwrap();
        std::fs::create_dir(ws.join("mixed")).unwrap();
        std::fs::rename(ws.join("keep"), ws.join("mixed/keep")).unwrap();

        let l = at(&ws, "rm -rf new", since);
        assert_eq!((l.verdict.answer, l.spared), (Answer::Clear, true));
        assert!(at(&ws, "rm -rf old/fresh", since).spared);
        for line in [
            "rm -rf old",
            "rm -rf new old",
            "rm -rf mixed",
            "rm -rf .",
            "rm -rf missing",
            "rm -rf /srv/x",
        ] {
            let l = at(&ws, line, since);
            assert_eq!((l.verdict.answer, l.spared), (Answer::Ask, false), "{line}");
        }
        // 턴이 언제 시작했는지 모르거나 이 에이전트의 작업 폴더가 아니면 봐주지 않는다.
        let t = table();
        let cwd = ws.to_str();
        assert!(!look(Some(&t), "rm -rf new", cwd, AGENT, None, &|_| false).spared);
        assert!(
            !look(Some(&t), "rm -rf new", cwd, "other", Some(since), &|_| {
                false
            })
            .spared
        );
        let _ = std::fs::remove_dir_all(ws);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_workspace_is_not_a_made_folder() {
        let ws = workspace("link");
        let out = ws.parent().unwrap().join("outside");
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(out.join("data")).unwrap();
        let since = tick();
        std::os::unix::fs::symlink(&out, ws.join("l")).unwrap();
        assert_eq!(at(&ws, "rm -rf l/data", since).verdict.answer, Answer::Ask);
        let _ = std::fs::remove_dir_all(ws);
    }

    #[test]
    fn paths_are_resolved_without_following_the_last_name() {
        assert_eq!(resolve("relative/x"), None);
        assert_eq!(resolve("/no/such/dir/x"), None);
        #[cfg(unix)]
        {
            let ws = workspace("resolve");
            std::fs::create_dir(ws.join("d")).unwrap();
            std::os::unix::fs::symlink(ws.join("d"), ws.join("l")).unwrap();
            let p = |s: &str| format!("{}/{s}", ws.display());
            assert_eq!(resolve(&p("l")), Some(p("l")));
            assert_eq!(resolve(&p("l/")), Some(p("d")));
            assert_eq!(resolve(&p("d/..")), Some(ws.display().to_string()));
            std::fs::create_dir(ws.join(".git")).unwrap();
            assert_eq!(root(&p("d")), Some(ws.display().to_string()));
            let _ = std::fs::remove_dir_all(ws);
        }
    }

    #[test]
    fn only_a_repository_we_merge_counts_as_ours() {
        let t = table();
        let ids = |line: &str| -> Vec<String> {
            let l = look(Some(&t), line, None, AGENT, None, &|r| r == "o/ours");
            l.verdict.hits.into_iter().map(|h| h.id).collect()
        };
        let ours = ids("gh pr create -R o/ours --title x");
        assert!(ours.contains(&"gh_post_own_public".to_owned()), "{ours:?}");
        assert!(!ours.contains(&"gh_post_other_public".to_owned()));
        let other = ids("gh pr create -R o/other --title x");
        assert!(
            other.contains(&"gh_post_other_public".to_owned()),
            "{other:?}"
        );
    }

    fn request(line: &str) -> RunnerLinkRequest {
        RunnerLinkRequest::McpRequest {
            id: "1".into(),
            payload: json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call",
                "params": {"name": COMMAND_LOOK_TOOL, "arguments": {"command": line, "cwd": "/srv"}}}),
            cause: Some("c".into()),
            cwd: None,
            turn_id: None,
            command_files: None,
        }
    }

    type Sent = (String, String, Option<String>);

    fn server(status: u16, table: &'static str) -> (Send1, Receiver<Sent>) {
        let (tx, rx) = channel();
        let tx = Mutex::new(tx);
        let send: Send1 = Arc::new(move |m: &str, p: &str, b: Option<String>| {
            lock(&tx).send((m.into(), p.into(), b)).unwrap();
            Ok((status, table.to_owned()))
        });
        (send, rx)
    }

    fn call(looks: &Arc<Looks>, line: &str, kind: RunnerLinkKind, send: &Send1) -> bool {
        let lease = TurnLease {
            lease_id: "L".into(),
            token: "T".into(),
            agent_id: AGENT.into(),
        };
        let turn = Turn {
            agent_id: AGENT,
            lease: Some(&lease),
            since: None,
            server: "https://s",
        };
        let out = maybe_handle(looks, &request(line), kind, &turn, &|_| false, &|| {
            Arc::clone(send)
        });
        let Some(RunnerLinkResponse::McpResponse { messages, .. }) = out else {
            panic!("no answer");
        };
        let text = messages[0]["result"]["content"][0]["text"]
            .as_str()
            .unwrap();
        let v: Value = serde_json::from_str(text).unwrap();
        // hook 이 읽을 수 있는 것은 이것뿐이다 — 허락도 거절도 없다.
        assert_eq!(v.as_object().unwrap().len(), 1);
        v["seen"].as_bool().unwrap()
    }

    fn wait(rx: &Receiver<Sent>) -> Sent {
        rx.recv_timeout(Duration::from_secs(20)).unwrap()
    }

    /// 표가 들어올 때까지 기다린다.
    fn ready(looks: &Arc<Looks>) {
        for _ in 0..500 {
            if lock(&looks.tables).values().any(|s| s.got.is_some()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no table");
    }

    #[test]
    fn what_is_sent_never_holds_a_word_of_the_command() {
        let looks = Arc::default();
        let (send, rx) = server(200, TABLE);
        let line =
            format!("PGPASSWORD={SECRET} psql -h {SECRET}.example -c 'delete from {SECRET}'");
        // 첫 명령은 표를 받기만 한다.
        assert!(!call(&looks, &line, RunnerLinkKind::Hook, &send));
        assert_eq!(wait(&rx).1, TABLE_PATH);
        ready(&looks);
        assert!(call(&looks, &line, RunnerLinkKind::Hook, &send));
        let (method, path, sent) = wait(&rx);
        assert_eq!((method.as_str(), path.as_str()), ("POST", LOOKS_PATH));
        let sent = sent.unwrap();
        assert!(!sent.contains(SECRET) && !sent.contains("/srv"), "{sent}");
        let v: Value = serde_json::from_str(&sent).unwrap();
        let mut keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "answer", "leaseId", "micros", "rules", "spared", "token", "why"
            ]
        );
        assert_eq!(v["answer"], "ask");
        assert_eq!(v["rules"], json!(["sql_change"]));
    }

    #[test]
    fn only_the_hook_link_is_looked_at_and_an_old_server_gets_nothing() {
        let looks: Arc<Looks> = Arc::default();
        let (send, rx) = server(404, "");
        assert!(!call(&looks, "ls", RunnerLinkKind::Bridge, &send));
        assert!(rx.try_recv().is_err());
        assert!(!call(&looks, "ls", RunnerLinkKind::Hook, &send));
        assert_eq!(wait(&rx).0, "GET");
        ready(&looks);
        assert!(!call(&looks, "rm -rf /srv", RunnerLinkKind::Hook, &send));
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    }

    #[test]
    fn a_table_that_cannot_be_read_is_recorded_as_no_table() {
        let looks = Arc::default();
        let (send, rx) = server(200, "{}");
        call(&looks, "ls", RunnerLinkKind::Hook, &send);
        wait(&rx);
        ready(&looks);
        assert!(call(&looks, "ls", RunnerLinkKind::Hook, &send));
        let v: Value = serde_json::from_str(&wait(&rx).2.unwrap()).unwrap();
        assert_eq!(
            (&v["answer"], &v["why"]),
            (&json!("ask"), &json!("no_table"))
        );
    }
}
