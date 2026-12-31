//! 되돌리기 어려운 명령의 기록 `command.look` — Claude 의 PreToolUse hook(`hook look`)이 셸 명령마다 한 번 묻는다. **적기만** 한다.
//!
//! 흐름: ① hook 소켓만 ② 턴 임대 ③ 서버의 표(`GET /agent/undo-table`) ④ [`harkroom_proto::hard_to_undo::judge`] ⑤ 답과 걸린 줄의
//! 이름만 서버로(`POST /agent/command-looks`).
//!
//! - 적기만 하는 hook(`hook look`)에 돌려주는 것은 언제나 `{"seen": …}` 뿐이다. 명령을 막거나 묻거나 허락하지 않고, 어디서 실패해도
//!   명령은 그대로 실행된다. **지금 러너가 까는 것은 이것뿐이다.**
//! - 막는 hook(`hook look --guard`)에는 판정까지 마쳤을 때만 [`Pass`] 를 더해 준다. 없으면 hook 이 막는다. 허락하는 값은 없다.
//! - 적은 줄은 세는 데만 쓴다. **허락하거나 묻지 않을 근거로 쓰지 않는다**.
//! - **명령의 글자·폴더·이름은 이 프로세스 밖으로 나가지 않는다.** 서버로 가는 것은 [`body`] 의 칸뿐이고, 로그에도 싣지 않는다.
//! - 새 판정기가 볼 것(어디에 닿나, 얼마나 보내나)은 [`needs_of`] 가 갈래와 수로만 읽어 같은 본문에 싣는다. 답을 돌려준 뒤에 읽으므로 지금 판정과
//!   명령을 늦추지 않고, 읽다가 멈추면 그 칸만 빈다.
//! - 표를 받기 전(오퍼레이터가 막 떴을 때)의 명령은 적지 않는다 — 명령이 네트워크를 기다리지 않게, 표는 뒤에서 받는다.
//! - [`Scene`] 에는 이 프로세스가 파일 시스템에서 본 것만 넣는다. 만든 폴더는 [`born_in_turn`] 이 가린다. 시험용 DB·컨테이너(`trial`)는
//!   확인할 길이 아직 없어 비워 둔다 — 그래서 그 대상의 줄은 실제보다 많이 걸린다.
use crate::turn_leases::TurnLease;
use crate::turn_peek::{tool_call, tool_result};
use crate::turn_uploads::is_agent_turn_workspace;
use harkroom_proto::hard_to_undo::{Answer, Repo, Scene, Table, Verdict, Why, judge};
use harkroom_proto::judge::{Needs, needs};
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
/// 기록이 꺼진 서버가 404 의 `error.code` 에 적는 낱말. 이 낱말이 없는 404 는 받지 못한 것으로 본다.
const OFF_CODE: &str = "command_look_off";

/// 받은 표를 이만큼 쓰고 다시 받는다(그동안은 옛 표를 쓴다).
const TABLE_TTL: Duration = Duration::from_secs(600);
/// 받지 못했으면 이만큼 뒤에 다시 받는다. 「꺼졌다」는 답도 이만큼만 믿는다.
const TABLE_RETRY: Duration = Duration::from_secs(60);
/// 명령 하나에서 폴더를 훑는 상한(폴더가 여럿이어도 합쳐서) — 넘으면 이 턴이 만든 것으로 치지 않는다.
const WALK_MAX: usize = 20_000;
const WALK_TIME: Duration = Duration::from_millis(300);
/// 한꺼번에 떠 있는 전송. 넘으면 그 명령은 적지 않는다.
const SENDING_MAX: usize = 16;
/// 한 명령에서 싣는 줄 이름의 상한(서버와 같은 값).
const RULES_MAX: usize = 16;
/// 한 명령에서 크기를 보는, 보낼 파일의 상한. 넘으면 양을 모르는 것으로 적는다.
const FILES_MAX: usize = 16;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// 서버에서 받은 표 하나.
#[derive(Clone)]
enum Got {
    /// 서버가 표를 주었다. 읽지 못한 표는 `None` 이고, 판정은 모두 묻는 쪽이 된다.
    Table(Option<Arc<Table>>),
    /// 서버가 기록이 꺼졌다고 답했다.
    Off,
}

/// 서버가 꺼졌다고 **이름을 대어** 답했나.
fn says_off(text: &str) -> bool {
    serde_json::from_str::<Value>(text).is_ok_and(|v| v["error"]["code"] == OFF_CODE)
}

struct Slot {
    got: Option<Got>,
    next: Instant,
    fetching: bool,
    /// 마지막으로 보낸 요청의 번호.
    asked: u64,
    /// 지금 쓰는 답을 받은 요청의 번호.
    answered: u64,
}

impl Slot {
    fn new() -> Self {
        Self {
            got: None,
            next: Instant::now(),
            fetching: false,
            asked: 0,
            answered: 0,
        }
    }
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
        let slot = t.entry(server.to_owned()).or_insert_with(Slot::new);
        let fetch = !slot.fetching && slot.next <= Instant::now();
        slot.fetching |= fetch;
        // 꺼졌다는 답은 때가 지나면 믿지 않는다. 표는 새것을 받을 때까지 쓴다.
        let old = slot.next <= Instant::now();
        let got = slot.got.clone();
        (got.filter(|g| !(old && matches!(g, Got::Off))), fetch)
    }

    /// 표를 묻기 직전에 받는 번호 — 답을 [`Looks::store`] 에 넣을 때 같이 준다.
    fn number(&self, server: &str) -> u64 {
        let mut t = lock(&self.tables);
        let slot = t.entry(server.to_owned()).or_insert_with(Slot::new);
        slot.asked += 1;
        slot.asked
    }

    /// `asked` 는 이 답을 부른 요청의 번호다. 더 늦게 보낸 요청의 답을 이미 쓰고 있으면 버린다.
    fn store(&self, server: &str, asked: u64, answer: Result<(u16, String), String>) {
        let (got, wait) = match answer {
            Ok((200, text)) => {
                let table = Table::parse(&text)
                    .inspect_err(|_| eprintln!("command.look: 받은 표를 읽지 못했다"))
                    .ok();
                (Some(Got::Table(table.map(Arc::new))), TABLE_TTL)
            }
            Ok((404, text)) if says_off(&text) => (Some(Got::Off), TABLE_RETRY),
            _ => (None, TABLE_RETRY),
        };
        let mut t = lock(&self.tables);
        if let Some(slot) = t.get_mut(server) {
            slot.fetching = false;
            if asked < slot.answered {
                return;
            }
            if got.is_some() {
                slot.answered = asked;
            }
            slot.next = Instant::now() + wait;
            // 받지 못했으면 있던 표는 두고, 꺼졌다는 답은 버린다.
            if got.is_some() || matches!(slot.got, Some(Got::Off)) {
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
        .spawn(move || {
            let asked = l.number(&url);
            l.store(&url, asked, send("GET", TABLE_PATH, None));
        });
    if up.is_err() {
        looks.store(server, looks.number(server), Err("spawn".into()));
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
fn post(looks: &Arc<Looks>, send: &Send1, body: impl FnOnce() -> String + Send + 'static) -> bool {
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
            if let Some(body) = quietly(body) {
                let _ = send("POST", LOOKS_PATH, Some(body));
            }
        })
        .is_ok()
}

/// 이 기기의 디스크가 아닌 곳을 가리킬 수 있는 꼴인가(`//이름/…` 과 그 `\` 꼴). 링크를 풀면 나오는 `\\?\C:` 는 이 기기다.
fn names_a_host(path: &Path) -> bool {
    match path.as_os_str().as_encoded_bytes() {
        [b'\\', b'\\', b'?', b'\\', disk, b':', ..] => !disk.is_ascii_alphabetic(),
        [b'/' | b'\\', b'/' | b'\\', ..] => true,
        _ => false,
    }
}

/// 마지막 이름은 끝에 `/` 가 있을 때만 푼다 — [`Scene::resolve`] 의 약속.
fn resolve(path: &str) -> Option<String> {
    let whole = |p: &Path| Some(std::fs::canonicalize(p).ok()?.to_str()?.to_owned());
    let p = Path::new(path);
    if !p.is_absolute() || (cfg!(windows) && names_a_host(p)) {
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

/// 이 턴의 작업 폴더(심링크를 푼 것) — 러너가 알린 것만 믿고, 지금 폴더가 그 안일 때만이다. 같은 에이전트의 다른 스레드 폴더는 아니다.
fn workspace_of(cwd: &str, told: &str, agent_id: &str) -> Option<PathBuf> {
    let real = std::fs::canonicalize(told).ok()?;
    let here = std::fs::canonicalize(cwd).ok()?;
    (is_agent_turn_workspace(&real, agent_id) && here.starts_with(&real)).then_some(real)
}

/// 이름이 여럿인 파일이면 그 이름의 수와 파일의 번호.
#[cfg(unix)]
fn shared(m: &std::fs::Metadata) -> Option<(u64, (u64, u64))> {
    use std::os::unix::fs::MetadataExt;
    (m.is_file() && m.nlink() > 1).then(|| (m.nlink(), (m.dev(), m.ino())))
}
#[cfg(not(unix))]
fn shared(_: &std::fs::Metadata) -> Option<(u64, (u64, u64))> {
    None
}

/// 명령 하나가 폴더를 훑는 동안의 셈.
struct Walk {
    since: SystemTime,
    start: Instant,
    left: usize,
    /// 이 턴 전부터 있던, 이름이 여럿인 파일 — 번호마다 이름의 수와 훑은 이름들.
    old: HashMap<(u64, u64), (u64, HashSet<PathBuf>)>,
}

impl Walk {
    fn new(since: SystemTime) -> Self {
        Self {
            since,
            start: Instant::now(),
            left: WALK_MAX,
            old: HashMap::new(),
        }
    }

    /// 이 턴에 생겼나. 같은 파일 시스템에서 옮겨 온 것은 생긴 때가 옛것이고, 다른 파일 시스템에서 옮겨 온 것은 고친 때가 옛것이다.
    fn fresh(&self, m: &std::fs::Metadata) -> bool {
        [m.created(), m.modified()]
            .into_iter()
            .all(|at| at.is_ok_and(|at| at >= self.since))
    }

    /// `path` 와 그 아래가 모두 이 턴에 생겼나. 다른 이름이 남아 있는 파일(하드 링크)은 지워도 내용이 남으니 이름만 세어 둔다
    /// ([`Walk::loses`]). 다 보지 못하면 거짓이다.
    fn born(&mut self, path: &Path) -> bool {
        let mut todo = vec![path.to_path_buf()];
        while let Some(p) = todo.pop() {
            if self.left == 0 || self.start.elapsed() > WALK_TIME {
                return false;
            }
            self.left -= 1;
            let Ok(m) = std::fs::symlink_metadata(&p) else {
                return false;
            };
            if !self.fresh(&m) {
                let Some((names, id)) = shared(&m) else {
                    return false;
                };
                let seen = self.old.entry(id).or_default();
                seen.0 = names;
                seen.1.insert(p);
                continue;
            }
            if m.is_dir() {
                let Ok(entries) = std::fs::read_dir(&p) else {
                    return false;
                };
                for e in entries {
                    match e {
                        // 훑을 것이 상한을 넘으면 다 모으지 않는다.
                        Ok(e) if todo.len() < self.left => todo.push(e.path()),
                        _ => return false,
                    }
                }
            }
        }
        true
    }

    /// 전부터 있던 파일의 이름이 모두 훑은 자리에 있다 — 지우면 내용까지 사라진다.
    fn loses(&self) -> bool {
        self.old
            .values()
            .any(|(names, seen)| seen.len() as u64 >= *names)
    }
}

/// 판정이 물은 자리들 가운데 이 턴이 만든 것. 작업 폴더 안만 보고, 없는 이름이면 그것이 들어갈 폴더를 본다.
fn made(asked: &HashSet<String>, workspace: &Path, since: SystemTime) -> Vec<String> {
    let mut places: Vec<&Path> = asked
        .iter()
        .filter_map(|p| {
            Path::new(p)
                .ancestors()
                .find(|d| std::fs::symlink_metadata(d).is_ok())
        })
        .filter(|real| *real != workspace && real.starts_with(workspace))
        .collect();
    // 바깥 폴더부터 — 그것이 이 턴의 것이면 안쪽은 다시 훑지 않는다.
    places.sort_unstable();
    places.dedup();
    let mut walk = Walk::new(since);
    let mut found: Vec<&Path> = Vec::new();
    for p in places {
        if found.iter().any(|f| p.starts_with(f)) || walk.born(p) {
            found.push(p);
        }
    }
    if walk.loses() {
        return Vec::new();
    }
    found
        .into_iter()
        .filter_map(|p| p.to_str().map(str::to_owned))
        .collect()
}

/// 판정과, 만든 폴더라서 묻지 않게 됐는가.
pub struct Look {
    pub verdict: Verdict,
    pub spared: bool,
}

/// 명령 한 줄을 본다. 폴더를 훑는 일은 묻게 된 명령에만 한다. `workspace` 는 러너가 알린 이 턴의 작업 폴더다.
pub fn look(
    table: Option<&Table>,
    line: &str,
    cwd: Option<&str>,
    agent_id: &str,
    workspace: Option<&str>,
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
        let ws = workspace_of(cwd?, workspace?, agent_id)?;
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

/// 명령에 필요한 것 — 갈래와 수뿐이다. 보낼 파일은 크기만 보고 이름은 버린다.
fn needs_of(line: &str, cwd: Option<&str>) -> Needs {
    let (mut n, files) = needs(line);
    n.send_open |= files.len() > FILES_MAX;
    for f in files.iter().take(FILES_MAX) {
        let path = cwd.map_or_else(|| PathBuf::from(&f.0), |d| Path::new(d).join(&f.0));
        if names_a_host(&path) {
            n.send_open = true;
            continue;
        }
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() && path.is_absolute() => n.add_sent(m.len()),
            _ => n.send_open = true,
        }
    }
    n.capped()
}

/// 막는 hook 이 읽는 답.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
    /// 물을 명령이 아니다. **허락이 아니다** — 하네스의 검사는 그대로 한다.
    None,
    /// 묻는다.
    Ask,
    /// 서버가 기록이 꺼졌다고 방금(1분 안에) 답했다.
    Off,
}

impl Pass {
    pub fn name(self) -> &'static str {
        match self {
            Pass::None => "none",
            Pass::Ask => "ask",
            Pass::Off => "off",
        }
    }
}

thread_local! {
    static JUDGING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 패닉하면 `None`. 기본 패닉 글에는 다루던 글(명령 조각)이 섞일 수 있어, 이 안의 패닉은 자리만 로그에 남긴다.
fn quietly<T>(f: impl FnOnce() -> T) -> Option<T> {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if JUDGING.get() {
                eprintln!("{}", panic_line(info.location()));
            } else {
                before(info);
            }
        }));
    });
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            JUDGING.set(self.0);
        }
    }
    let _reset = Reset(JUDGING.replace(true));
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).ok()
}

fn panic_line(at: Option<&std::panic::Location>) -> String {
    let at = at.map_or_else(String::new, |l| format!(" ({}:{})", l.file(), l.line()));
    format!("command.look: 판정이 멈췄다{at}")
}

fn is_look(req: &RunnerLinkRequest) -> bool {
    matches!(req, RunnerLinkRequest::McpRequest { payload, .. }
        if tool_call(payload).and_then(|c| c.pointer("/params/name")).and_then(Value::as_str) == Some(COMMAND_LOOK_TOOL))
}

/// 부르는 턴 — 링크가 확인한 값만.
pub struct Turn<'a> {
    pub agent_id: &'a str,
    pub lease: Option<&'a TurnLease>,
    /// 러너가 알린 이 턴의 작업 폴더.
    pub workspace: Option<&'a str>,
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
    let guard = payload.pointer("/params/arguments/guard") == Some(&Value::Bool(true));
    let (seen, pass) = Some(kind)
        .filter(|k| *k == RunnerLinkKind::Hook)
        .and_then(|_| quietly(|| run(looks, payload, turn, ours, &send(), guard)))
        .unwrap_or((false, None));
    let mut out = json!({ "seen": seen });
    if let Some(p) = pass.filter(|_| guard) {
        out["pass"] = json!(p.name());
    }
    let rpc = payload.get("id").cloned().unwrap_or(Value::Null);
    Some(RunnerLinkResponse::McpResponse {
        id: id.clone(),
        messages: vec![tool_result(rpc, &out)],
    })
}

/// (적었는가, 막는 hook 의 답). 판정하지 못했으면 뒤의 것이 없다.
fn run(
    looks: &Arc<Looks>,
    payload: &Value,
    turn: &Turn<'_>,
    ours: &dyn Fn(&str) -> bool,
    send: &Send1,
    guard: bool,
) -> (bool, Option<Pass>) {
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
        return (false, None);
    };
    let (mut got, fetch) = looks.table(turn.server);
    if guard && got.is_none() {
        // 막는 hook 은 답 없이 지나가지 못한다 — 다른 명령이 받는 중이어도 기다리지 않고 여기서 받는다.
        let asked = looks.number(turn.server);
        looks.store(turn.server, asked, send("GET", TABLE_PATH, None));
        got = looks.table(turn.server).0;
    } else if fetch {
        refresh(looks, turn.server, send);
    }
    let table = match got {
        Some(Got::Table(table)) => table,
        Some(Got::Off) => return (false, Some(Pass::Off)),
        None => return (false, None),
    };
    let t = Instant::now();
    let l = look(
        table.as_deref(),
        line,
        arg("cwd"),
        turn.agent_id,
        turn.workspace,
        turn.since,
        ours,
    );
    let pass = match l.verdict.answer {
        Answer::Ask => Pass::Ask,
        // 못 읽은 것도 허락이 아니라 「여기서는 묻지 않는다」이다.
        Answer::Clear | Answer::Unread => Pass::None,
    };
    let mut out = body(lease, &l, t.elapsed());
    let (line, cwd) = (line.to_owned(), arg("cwd").map(str::to_owned));
    let sent = post(looks, send, move || {
        let n = quietly(|| needs_of(&line, cwd.as_deref()));
        out["needs"] = n.map_or(Value::Null, |n| json!(n));
        out.to_string()
    });
    (sent, Some(pass))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{Receiver, channel};

    const AGENT: &str = "a1";
    const TABLE: &str = include_str!("../../harkroom-server/src/core/hard_to_undo.json");
    const SECRET: &str = "s3cr3t-value";
    const OFF: &str = r#"{"error":{"code":"command_look_off","message":"off"}}"#;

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
        let ws = ws.to_str();
        look(Some(&t), line, ws, AGENT, ws, Some(since), &|_| false)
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
        for (agent, told, since) in [
            (AGENT, cwd, None),
            ("other", cwd, Some(since)),
            (AGENT, None, Some(since)),
        ] {
            let l = look(Some(&t), "rm -rf new", cwd, agent, told, since, &|_| false);
            assert!(!l.spared, "{agent} {told:?}");
        }
        let _ = std::fs::remove_dir_all(ws);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_of_another_thread_is_not_ours() {
        let ws = workspace("threads");
        let other = ws.with_file_name("harkroom-other");
        let _ = std::fs::remove_dir_all(&other);
        let since = tick();
        std::fs::create_dir_all(other.join("new")).unwrap();
        std::fs::create_dir(ws.join("new")).unwrap();
        let t = table();
        let go = |line: &str, cwd: &Path| {
            let (cwd, told) = (cwd.to_str(), ws.to_str());
            look(Some(&t), line, cwd, AGENT, told, Some(since), &|_| false).spared
        };
        assert!(go("rm -rf new", &ws));
        // 다른 스레드의 폴더로 옮겨 가도, 그 폴더를 가리켜도 봐주지 않는다.
        assert!(!go("rm -rf new", &other));
        assert!(!go("rm -rf ../harkroom-other/new", &ws));
        let _ = std::fs::remove_dir_all(ws.parent().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn what_was_there_before_the_turn_is_not_made_by_it() {
        let ws = workspace("before");
        std::fs::write(ws.join("both"), "x").unwrap();
        std::fs::write(ws.join("kept"), "x").unwrap();
        let since = tick();
        // 다른 파일 시스템에서 옮겨 온 것 — 새로 생기지만 고친 때는 옛것이다.
        let day_ago = since - Duration::from_secs(86_400);
        let stamp = |p: &Path| {
            let f = std::fs::File::open(p).unwrap();
            f.set_modified(day_ago).unwrap();
        };
        std::fs::create_dir_all(ws.join("file")).unwrap();
        std::fs::write(ws.join("file/old"), "x").unwrap();
        stamp(&ws.join("file/old"));
        std::fs::create_dir_all(ws.join("dir/sub")).unwrap();
        stamp(&ws.join("dir/sub"));
        // 이름이 둘인 옛 파일 — 하나라도 남으면 내용이 남는다.
        for d in ["l1", "l2", "l3"] {
            std::fs::create_dir(ws.join(d)).unwrap();
        }
        std::fs::hard_link(ws.join("both"), ws.join("l1/a")).unwrap();
        std::fs::rename(ws.join("both"), ws.join("l2/b")).unwrap();
        std::fs::hard_link(ws.join("kept"), ws.join("l3/c")).unwrap();
        for (line, spared) in [
            ("rm -rf file", false),
            ("rm -rf dir", false),
            ("rm -rf l1", true),
            ("rm -rf l2", true),
            ("rm -rf l1 l2", false),
            ("rm -rf l3 l3/", true),
        ] {
            assert_eq!(at(&ws, line, since).spared, spared, "{line}");
        }
        let _ = std::fs::remove_dir_all(ws);
    }

    #[cfg(unix)]
    #[test]
    fn one_command_has_one_budget_for_walking() {
        let ws = workspace("budget");
        let since = tick();
        for d in ["a", "b"] {
            std::fs::create_dir(ws.join(d)).unwrap();
            for n in 0..20 {
                std::fs::write(ws.join(d).join(n.to_string()), "").unwrap();
            }
        }
        let mut walk = Walk::new(since);
        walk.left = 30;
        assert!(walk.born(&ws.join("a")));
        assert!(!walk.born(&ws.join("b")));
        let mut late = Walk::new(since);
        late.start = Instant::now().checked_sub(WALK_TIME * 2).unwrap();
        assert!(!late.born(&ws.join("a")));
        let _ = std::fs::remove_dir_all(ws);
    }

    #[test]
    fn a_panic_leaves_only_its_place() {
        assert_eq!(quietly(|| 1), Some(1));
        let r = quietly(|| -> u8 { panic!("{SECRET}") });
        assert_eq!(r, None);
        assert!(!JUDGING.get());
        // 안쪽이 끝나도 바깥은 아직 판정하는 중이다.
        assert_eq!(
            quietly(|| quietly(|| 1).map(|_| JUDGING.get())),
            Some(Some(true))
        );
        let line = panic_line(Some(std::panic::Location::caller()));
        assert!(line.contains("turn_command_look.rs:"), "{line}");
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
            let l = look(Some(&t), line, None, AGENT, None, None, &|r| r == "o/ours");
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
            workspace: None,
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

    /// 막는 hook 이 묻는 꼴 — 답의 `pass`.
    fn guarded(looks: &Arc<Looks>, line: &str, kind: RunnerLinkKind, send: &Send1) -> Value {
        let mut req = request(line);
        if let RunnerLinkRequest::McpRequest { payload, .. } = &mut req {
            payload["params"]["arguments"]["guard"] = json!(true);
        }
        let lease = TurnLease {
            lease_id: "L".into(),
            token: "T".into(),
            agent_id: AGENT.into(),
        };
        let turn = Turn {
            agent_id: AGENT,
            lease: Some(&lease),
            workspace: None,
            since: None,
            server: "https://s",
        };
        let out = maybe_handle(looks, &req, kind, &turn, &|_| false, &|| Arc::clone(send));
        let Some(RunnerLinkResponse::McpResponse { messages, .. }) = out else {
            panic!("no answer");
        };
        let text = &messages[0]["result"]["content"][0]["text"];
        let v: Value = serde_json::from_str(text.as_str().unwrap()).unwrap();
        v["pass"].clone()
    }

    #[test]
    fn a_guard_hears_an_answer_only_when_the_command_was_judged() {
        let hook = RunnerLinkKind::Hook;
        // 첫 명령도 표를 받아 판정한다.
        let (send, _rx) = server(200, TABLE);
        let looks = Arc::default();
        assert_eq!(guarded(&looks, "rm -rf /srv", hook, &send), "ask");
        assert_eq!(guarded(&looks, "ls", hook, &send), "none");
        assert_eq!(guarded(&looks, "some-tool x", hook, &send), "none");
        assert_eq!(guarded(&looks, " ", hook, &send), Value::Null);
        let bridge = RunnerLinkKind::Bridge;
        assert_eq!(guarded(&looks, "ls", bridge, &send), Value::Null);
        // 표를 못 받았으면 답이 없고, 읽지 못한 표면 묻는다. 꺼졌다는 답은 이름이 있을 때만 듣는다.
        for (status, table, want) in [
            (500, "", Value::Null),
            (200, "{}", json!("ask")),
            (404, OFF, json!("off")),
            (404, "", Value::Null),
            (404, r#"{"error":{"code":"not_found"}}"#, Value::Null),
            (404, "<html>command_look_off</html>", Value::Null),
            (503, OFF, Value::Null),
        ] {
            let (send, _rx) = server(status, table);
            assert_eq!(
                guarded(&Arc::default(), "ls", hook, &send),
                want,
                "{status}"
            );
        }
    }

    /// 방금 물어 바로 받은 답.
    fn put(looks: &Arc<Looks>, answer: Result<(u16, String), String>) {
        looks.store("https://s", looks.number("https://s"), answer);
    }

    #[test]
    fn a_late_answer_to_an_earlier_request_is_dropped() {
        let s = "https://s";
        let looks: Arc<Looks> = Arc::default();
        let (first, second) = (looks.number(s), looks.number(s));
        looks.store(s, second, Ok((200, TABLE.into())));
        for late in [Ok((404, OFF.into())), Ok((503, String::new()))] {
            looks.store(s, first, late);
            assert!(matches!(looks.table(s), (Some(Got::Table(_)), false)));
        }
        // 뒤에 보낸 요청이 답을 받지 못했으면 앞 요청의 답을 쓴다.
        let looks: Arc<Looks> = Arc::default();
        let (first, second) = (looks.number(s), looks.number(s));
        looks.store(s, second, Err("down".into()));
        looks.store(s, first, Ok((200, TABLE.into())));
        assert!(matches!(looks.table(s).0, Some(Got::Table(_))));
        // 새로 물은 답은 언제나 쓴다.
        put(&looks, Ok((404, OFF.into())));
        assert!(matches!(looks.table(s).0, Some(Got::Off)));
    }

    /// 다음 명령이 다시 묻게 한다.
    fn expire(looks: &Arc<Looks>) {
        for s in lock(&looks.tables).values_mut() {
            s.next = Instant::now();
        }
    }

    #[test]
    fn a_failed_answer_never_replaces_the_table() {
        let looks: Arc<Looks> = Arc::default();
        looks.table("https://s");
        put(&looks, Ok((200, TABLE.into())));
        for (status, text) in [
            (404, ""),
            (404, r#"{"error":{"code":"not_found"}}"#),
            (503, OFF),
        ] {
            put(&looks, Ok((status, text.into())));
            let (send, _rx) = server(status, "");
            let answer = guarded(&looks, "rm -rf /srv/x", RunnerLinkKind::Hook, &send);
            assert_eq!(answer, "ask", "{status} {text}");
        }
        put(&looks, Ok((404, OFF.into())));
        assert!(matches!(looks.table("https://s").0, Some(Got::Off)));
        let slots = lock(&looks.tables);
        let left = slots["https://s"].next - Instant::now();
        assert!(left <= Duration::from_secs(60), "{left:?}");
    }

    #[test]
    fn an_old_off_is_asked_again_and_dropped_when_unanswered() {
        let hook = RunnerLinkKind::Hook;
        let looks: Arc<Looks> = Arc::default();
        let (off, _rx) = server(404, OFF);
        assert_eq!(guarded(&looks, "ls", hook, &off), "off");
        // 때가 지난 답으로 지나가지 않는다 — 다른 명령이 받는 중이어도 스스로 묻는다.
        expire(&looks);
        assert!(looks.table("https://s").1, "이 부름이 받는 중으로 바꾼다");
        let (on, _rx) = server(200, TABLE);
        assert_eq!(guarded(&looks, "rm -rf /srv/x", hook, &on), "ask");
        // 다시 물었는데 답이 없으면 꺼졌다고 하지 않는다.
        put(&looks, Ok((404, OFF.into())));
        expire(&looks);
        let (down, _rx) = server(503, "");
        for _ in 0..2 {
            assert_eq!(guarded(&looks, "ls", hook, &down), Value::Null);
        }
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
                "answer", "leaseId", "micros", "needs", "rules", "spared", "token", "why"
            ]
        );
        assert_eq!(v["answer"], "ask");
        assert_eq!(v["rules"], json!(["sql_change"]));
        assert_eq!(v["needs"]["links"], json!(["login"]));
    }

    #[test]
    fn files_to_send_leave_only_their_size() {
        let ws = workspace("sent");
        std::fs::write(ws.join(SECRET), vec![0; 3000]).unwrap();
        let cwd = ws.to_str();
        let url = "https://a.example.com";
        let n = needs_of(&format!("curl -T {SECRET} {url}"), cwd);
        assert_eq!((n.send_kib, n.send_open), (3, false));
        assert!(!json!(n).to_string().contains(SECRET));
        // 없는 파일·폴더·어디인지 모르는 파일은 양을 모른다.
        for (line, cwd) in [
            (format!("curl -T none {url}"), cwd),
            (format!("curl -T . {url}"), cwd),
            (format!("curl -T {SECRET} {url}"), None),
            (
                format!("curl {} {url}", "-T none ".repeat(FILES_MAX + 1)),
                cwd,
            ),
        ] {
            let n = needs_of(&line, cwd);
            assert_eq!((n.send_kib, n.send_open), (0, true), "{line}");
        }
        // 이 기기의 디스크라고 확신하지 못하는 이름은 양을 모르는 것으로 적는다.
        let twice = format!("/{}/{SECRET}", ws.display());
        for line in [
            format!("curl -T {twice} {url}"),
            format!(r"curl -T '\\files\share\a' {url}"),
        ] {
            let n = needs_of(&line, cwd);
            assert_eq!((n.send_kib, n.send_open), (0, true), "{line}");
        }
        for (path, want) in [
            ("//files/share/a", true),
            (r"\\files\share\a", true),
            (r"/\files/a", true),
            (r"\\?\UNC\files\a", true),
            (r"\\.\pipe\a", true),
            (r"\\?\C:\w\a", false),
            (r"C:\w\a", false),
            ("/w/a", false),
        ] {
            assert_eq!(names_a_host(Path::new(path)), want, "{path}");
        }
        let _ = std::fs::remove_dir_all(ws);
    }

    #[test]
    fn only_the_hook_link_is_looked_at_and_a_server_that_is_off_gets_nothing() {
        let looks: Arc<Looks> = Arc::default();
        let (send, rx) = server(404, OFF);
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
