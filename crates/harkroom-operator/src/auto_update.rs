//! `serve` 안의 자동 업데이트 — 묶음으로 깐 오퍼레이터가 스스로 판을 올린다.
//!
//! 길은 `update` 명령과 같다(`update::probe` → `fetch_files` → `apply`): 서명된 목록만 믿고, 오퍼레이터와 러너를 함께
//! 바꾼다. 이 모듈이 더하는 것은 **언제** 바꾸는가와 바꾼 **뒤**다.
//!
//! - 켜지는 조건: 릴리스 묶음(`bundle`)이고, 서명 공개키가 구워져 있고, 끄지 않았다. 앱 번들 안의 오퍼레이터는 앱
//!   업데이트가 맡으므로 여기서는 돌지 않는다.
//! - 바꾼 뒤에는 프로세스를 끝낸다 — 다시 띄우는 것은 감독(systemd `Restart=always`)이다. 감독이 없으면 스스로 끝내지
//!   않고 새 판이 있다는 줄만 찍는다(`--auto-update` 로 「다시 띄워 주는 것이 있다」고 알려 주면 바꾼다).
//! - 도는 턴이 없을 때 바꾼다. 오래 비지 않으면 그때 바꾼다 — 러너는 오퍼레이터 재시작에 죽지 않는다.
//! - 새 판이 뜨자마자 죽기를 되풀이하면 보관본(`.prev`)으로 되돌리고 그 판은 건너뛴다.
//! - 단계마다 서버에 `upgrade.progress` 를 낸다(받기·검증·풀기·재기동·성공·실패·되돌림). 재기동을 넘는 것(성공·되돌림)은
//!   상태 파일의 쪽지(`notes`)로 남겨 **다시 뜬 프로세스**가 서버에 붙은 뒤에 낸다. 실패 까닭은 정해 둔 낱말뿐이다 —
//!   오류 글(경로·주소가 섞일 수 있다)은 이 기기의 로그에만 남긴다.
use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Duration;

use harkroom_proto::p2::OperatorToServerFrame;
use serde_json::{Value, json};

use crate::update;

/// 끄는 env — `off`·`0`·`false`·`no`.
pub const ENV_SWITCH: &str = "HARKROOM_AUTO_UPDATE";
/// systemd 가 서비스에 심는 env — 있으면 감독 아래다.
const ENV_SYSTEMD: &str = "INVOCATION_ID";
/// 채널 표지(hello `updateChannel`) — 지금은 GitHub latest 하나뿐이다.
pub const CHANNEL: &str = "stable";

const TICK: Duration = Duration::from_secs(15);
const FIRST_CHECK_S: u64 = 90;
const CHECK_EVERY_S: u64 = 30 * 60;
const CHECK_MAX_S: u64 = 6 * 60 * 60;
/// 턴이 비기를 기다리는 상한 — 넘으면 도는 턴이 있어도 바꾼다.
const IDLE_WAIT_MAX_S: u64 = 2 * 60 * 60;
/// 연속으로 빈 것을 본 횟수(한 번은 턴과 턴 사이일 수 있다).
const IDLE_TICKS: u32 = 2;
/// 새 판이 이만큼 버티면 건강하다고 보고 「지켜보는 중」 표지를 지운다.
const HEALTHY_AFTER_S: u64 = 10 * 60;
/// 건강해지기 전에 이만큼 다시 뜨면 되돌린다.
const MAX_STARTS: u64 = 3;
/// 다시 뜬 뒤 이만큼 버틴 다음에 쪽지(성공·되돌림)를 서버에 낸다 — 뜨자마자 죽는 판이 「성공」을 내지 않게.
const REPORT_AFTER_S: u64 = 60;
/// 재기동 프레임을 큐에 넣은 뒤 링크가 내보낼 틈.
const RESTART_GRACE: Duration = Duration::from_secs(2);
const STATE_FILE: &str = ".harkroom-update-state.json";
const STATE_MAX_BYTES: u64 = 4 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// 돌지 않는다 — 까닭.
    Off(&'static str),
    /// 확인만 하고 새 판이 있으면 줄을 찍는다(감독이 없다).
    Notify,
    /// 확인하고 바꾸고 끝낸다.
    On,
}

fn switched_off(v: Option<&str>) -> bool {
    matches!(
        v.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("off" | "0" | "false" | "no")
    )
}

/// 켤지 정한다. `flag_off`·`flag_on` 은 `--no-auto-update`·`--auto-update`.
pub fn decide(
    install_kind: &str,
    has_pubkey: bool,
    env_switch: Option<&str>,
    supervised: bool,
    flag_off: bool,
    flag_on: bool,
) -> Mode {
    if flag_off || switched_off(env_switch) {
        return Mode::Off("꺼 두었다");
    }
    if install_kind != "bundle" {
        return Mode::Off(if install_kind == "app" {
            "앱 번들 안의 오퍼레이터다(앱 업데이트가 맡는다)"
        } else {
            "릴리스 묶음이 아니다"
        });
    }
    if !has_pubkey {
        return Mode::Off("이 빌드에는 업데이트 서명 공개키가 없다");
    }
    if supervised || flag_on {
        Mode::On
    } else {
        Mode::Notify
    }
}

/// 이 프로세스의 모드 — `args` 는 `serve` 의 인자.
pub fn mode_for(args: &[String], app_launched: bool) -> Mode {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let kind =
        crate::hello::install_kind_of(&exe, app_launched, !update::current_version().is_empty());
    decide(
        kind,
        update::has_pubkey(),
        std::env::var(ENV_SWITCH).ok().as_deref(),
        std::env::var(ENV_SYSTEMD).is_ok_and(|v| !v.is_empty()),
        args.iter().any(|a| a == "--no-auto-update"),
        args.iter().any(|a| a == "--auto-update"),
    )
}

// ---- 바꾼 뒤의 표지(되돌림) ----

/// 실행 파일 옆의 작은 상태 파일. `pending` 은 방금 바꾼 판을 지켜보는 중이라는 표지, `skip` 은 되돌린 판이다.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub pending: Option<Pending>,
    pub skip: Option<String>,
    /// 다시 뜬 프로세스가 서버에 낼 쪽지 — 인스턴스마다 하나(마지막 것).
    pub notes: BTreeMap<String, Note>,
}

/// 실패 까닭 — 서버에 가는 글은 이 낱말들뿐이다(소유자의 설정 화면에 보인다).
pub const ERR_DOWNLOAD: &str = "download failed";
pub const ERR_VERIFY: &str = "file size or sha256 mismatch";
pub const ERR_SIGNATURE: &str = "manifest signature or format invalid";
pub const ERR_INSTALL: &str = "install or self-check failed";
pub const ERR_ROLLBACK: &str = "rollback failed";
const ERRORS: &[&str] = &[
    ERR_DOWNLOAD,
    ERR_VERIFY,
    ERR_SIGNATURE,
    ERR_INSTALL,
    ERR_ROLLBACK,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteStage {
    /// 새 판으로 바꿨다 — 그 판으로 다시 떠서 붙으면 `healthy`.
    Healthy,
    /// 새 판(`to`)이 버티지 못해 `from` 으로 되돌렸다.
    RolledBack,
    /// 되돌리지 못했다 등 — `error` 가 까닭.
    Failed,
}

impl NoteStage {
    fn wire(self) -> &'static str {
        match self {
            Self::Healthy => "healthy",
            Self::RolledBack => "rolled_back",
            Self::Failed => "failed",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        [Self::Healthy, Self::RolledBack, Self::Failed]
            .into_iter()
            .find(|k| k.wire() == s)
    }
}

/// 재기동을 넘겨 전할 한 줄. `from` 은 앞 판, `to` 는 새 판이다(되돌림이면 `to` 가 되돌려진 판).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub stage: NoteStage,
    pub from: String,
    pub to: String,
    pub error: Option<&'static str>,
}

const NOTES_MAX: usize = 8;

fn put_note(notes: &mut BTreeMap<String, Note>, instance: &str, note: Note) {
    if notes.len() < NOTES_MAX || notes.contains_key(instance) {
        notes.insert(instance.to_string(), note);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub from: String,
    pub to: String,
    pub runner: bool,
    /// 이 판으로 뜬 횟수 — 인스턴스(커뮤니티)마다 따로 센다. 한 바이너리를 여러 `serve` 가 같이 쓴다.
    pub starts: BTreeMap<String, u64>,
}

const INSTANCES_MAX: usize = 32;

fn instance_key_ok(k: &str) -> bool {
    k.len() == 16 && k.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 인스턴스 열쇠 — 커뮤니티 뿌리 경로의 sha256 앞 16자(상태 파일에 경로를 적지 않는다).
pub fn instance_key(root: &str) -> String {
    ring::digest::digest(&ring::digest::SHA256, root.as_bytes())
        .as_ref()
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn version_field(v: &Value) -> Option<String> {
    v.as_str()
        .filter(|s| update::parse_version(s).is_some())
        .map(str::to_string)
}

pub fn parse_state(text: &str) -> State {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return State::default();
    };
    let pending = (|| {
        let p = v.get("pending")?;
        Some(Pending {
            from: version_field(p.get("from")?)?,
            to: version_field(p.get("to")?)?,
            runner: p.get("runner").and_then(Value::as_bool).unwrap_or(false),
            starts: p
                .get("starts")
                .and_then(Value::as_object)
                .map(|m| {
                    m.iter()
                        .filter(|(k, _)| instance_key_ok(k))
                        .filter_map(|(k, n)| Some((k.clone(), n.as_u64()?)))
                        .take(INSTANCES_MAX)
                        .collect()
                })
                .unwrap_or_default(),
        })
    })();
    let notes = v
        .get("notes")
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .filter(|(k, _)| instance_key_ok(k))
                .filter_map(|(k, n)| {
                    Some((
                        k.clone(),
                        Note {
                            stage: NoteStage::parse(n.get("stage")?.as_str()?)?,
                            from: version_field(n.get("from")?)?,
                            to: version_field(n.get("to")?)?,
                            // 정해 둔 낱말만 받는다 — 파일에 적힌 다른 글은 서버로 가지 않는다.
                            error: n
                                .get("error")
                                .and_then(Value::as_str)
                                .and_then(|e| ERRORS.iter().copied().find(|k| *k == e)),
                        },
                    ))
                })
                .take(NOTES_MAX)
                .collect()
        })
        .unwrap_or_default();
    State {
        pending,
        skip: v.get("skip").and_then(version_field),
        notes,
    }
}

pub fn state_json(s: &State) -> String {
    json!({
        "pending": s.pending.as_ref().map(|p| json!({
            "from": p.from, "to": p.to, "runner": p.runner, "starts": p.starts,
        })),
        "skip": s.skip,
        "notes": s.notes.iter().map(|(k, n)| (k.clone(), json!({
            "stage": n.stage.wire(), "from": n.from, "to": n.to, "error": n.error,
        }))).collect::<serde_json::Map<String, Value>>(),
    })
    .to_string()
}

fn state_path(exe: &Path) -> Option<PathBuf> {
    exe.parent().map(|d| d.join(STATE_FILE))
}

pub fn read_state(exe: &Path) -> State {
    let Some(path) = state_path(exe) else {
        return State::default();
    };
    match std::fs::metadata(&path) {
        Ok(m) if m.is_file() && m.len() <= STATE_MAX_BYTES => std::fs::read_to_string(&path)
            .map(|t| parse_state(&t))
            .unwrap_or_default(),
        _ => State::default(),
    }
}

/// 옆에 쓰고 rename 한다 — 반쯤 쓰인 상태 파일을 남기지 않는다.
pub fn write_state(exe: &Path, s: &State) -> Result<(), String> {
    let path = state_path(exe).ok_or("실행 파일의 폴더를 모른다")?;
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, state_json(s))
        .and_then(|_| std::fs::rename(&tmp, &path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("업데이트 상태를 적을 수 없다: {e}")
        })
}

/// 뜰 때의 판정.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartVerdict {
    /// 그대로 간다(적을 상태가 있으면 그 상태).
    Go(Option<State>),
    /// 이 판은 건강해지지 못했다 — 되돌리고 끝낸다. 상태는 되돌린 뒤 적을 것.
    RollBack { pending: Pending, next: State },
}

/// 방금 뜬 판(`current`)과 상태로 정한다(순수). `instance` 는 이 `serve` 의 열쇠.
pub fn on_start(state: &State, current: &str, instance: &str) -> StartVerdict {
    let Some(p) = &state.pending else {
        return StartVerdict::Go(None);
    };
    if p.to != current {
        // 지켜보던 판이 아니다(손으로 다른 판을 깔았거나 이미 되돌렸다) — 표지를 지운다.
        return StartVerdict::Go(Some(State {
            pending: None,
            skip: state.skip.clone(),
            notes: state.notes.clone(),
        }));
    }
    let starts = p.starts.get(instance).copied().unwrap_or(0);
    if starts >= MAX_STARTS {
        return StartVerdict::RollBack {
            pending: p.clone(),
            next: State {
                pending: None,
                skip: Some(p.to.clone()),
                notes: state.notes.clone(),
            },
        };
    }
    let mut next = p.clone();
    if next.starts.len() < INSTANCES_MAX || next.starts.contains_key(instance) {
        next.starts.insert(instance.to_string(), starts + 1);
    }
    StartVerdict::Go(Some(State {
        pending: Some(next),
        skip: state.skip.clone(),
        notes: state.notes.clone(),
    }))
}

/// `serve` 가 **소켓 자리를 쥔 뒤**, 일을 시작하기 전에 부른다. `true` 면 되돌렸으니 자리를 놓고 끝내라.
///
/// 자리를 못 잡은 프로세스(occupied)는 이 함수를 부르지 않는다 — 곧 끝나는 프로세스를 「시작」으로 세면 멀쩡한 새 판을
/// 되돌리고 건너뛰게 된다. 꺼져 있으면(`Mode::Off`) 상태 파일을 읽지도 쓰지도 않는다.
#[cfg(unix)]
pub fn rolled_back_on_start(mode: Mode, root: &str, log: &dyn Fn(&str)) -> bool {
    if matches!(mode, Mode::Off(_)) {
        return false;
    }
    let Ok((exe, runner)) = update::self_paths() else {
        return false;
    };
    check_start(&exe, runner.as_deref(), &instance_key(root), log)
}

/// 뜰 때의 세기·되돌림. `true` 면 되돌렸다(감독이 이전 판으로 다시 띄운다). `rolled_back_on_start` 로만 부른다.
#[cfg(unix)]
fn check_start(exe: &Path, runner: Option<&Path>, instance: &str, log: &dyn Fn(&str)) -> bool {
    let state = read_state(exe);
    match on_start(&state, update::current_version(), instance) {
        StartVerdict::Go(None) => false,
        StartVerdict::Go(Some(next)) => {
            if let Err(e) = write_state(exe, &next) {
                log(&format!("자동 업데이트: {e}"));
            }
            false
        }
        StartVerdict::RollBack { pending, mut next } => {
            let note = |stage, error| Note {
                stage,
                from: pending.from.clone(),
                to: pending.to.clone(),
                error,
            };
            let mut done = update::restore_prev(exe);
            if done.is_ok()
                && pending.runner
                && let Some(r) = runner
            {
                done = update::restore_prev(r);
            }
            match done {
                Ok(()) => {
                    // 다시 뜬 이전 판이 서버에 알린다 — 이 프로세스는 붙기 전에 끝난다.
                    put_note(&mut next.notes, instance, note(NoteStage::RolledBack, None));
                    let _ = write_state(exe, &next);
                    update::note_version(exe, &pending.from);
                    log(&format!(
                        "자동 업데이트: {} 이 {MAX_STARTS}번 뜨고도 {}분을 버티지 못했다 — {} 으로 되돌렸다. 이 판은 건너뛴다",
                        pending.to,
                        HEALTHY_AFTER_S / 60,
                        pending.from
                    ));
                    true
                }
                Err(e) => {
                    // 되돌리지 못하면 이 판으로 계속 간다 — 표지는 지워 같은 시도를 되풀이하지 않는다.
                    put_note(
                        &mut next.notes,
                        instance,
                        note(NoteStage::Failed, Some(ERR_ROLLBACK)),
                    );
                    let _ = write_state(exe, &next);
                    log(&format!(
                        "자동 업데이트: 되돌리지 못했다({e}) — 이 판으로 계속 간다"
                    ));
                    false
                }
            }
        }
    }
}

// ---- 주기(순수) ----

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// 목록을 확인하라 → `checked`.
    Check,
    /// 「새 판 있음」 줄을 찍어라(바꾸지 않는다).
    Notify(String),
    /// 지금 바꿔라 → 실패하면 `failed`. `forced` 는 턴이 비지 않았는데 상한을 넘겨 바꾸는 것.
    Apply {
        version: String,
        forced: bool,
    },
}

/// 언제 확인하고 언제 바꾸는가. 시각은 뜬 뒤의 초다.
#[derive(Debug)]
pub struct Schedule {
    apply: bool,
    next_check_s: u64,
    failures: u32,
    available: Option<String>,
    waiting_since_s: u64,
    idle_ticks: u32,
    notified: Option<String>,
}

impl Schedule {
    /// `jitter_s` 는 여러 기기가 같은 순간에 받지 않게 첫 확인을 흩는 값이다.
    pub fn new(mode: Mode, jitter_s: u64) -> Self {
        Self {
            apply: mode == Mode::On,
            next_check_s: FIRST_CHECK_S + jitter_s,
            failures: 0,
            available: None,
            waiting_since_s: 0,
            idle_ticks: 0,
            notified: None,
        }
    }

    pub fn step(&mut self, now_s: u64, turns_in_use: usize) -> Step {
        if let Some(v) = self.available.clone() {
            if !self.apply {
                self.available = None;
                if self.notified.as_deref() == Some(v.as_str()) {
                    return Step::Nothing;
                }
                self.notified = Some(v.clone());
                return Step::Notify(v);
            }
            self.idle_ticks = if turns_in_use == 0 {
                self.idle_ticks + 1
            } else {
                0
            };
            if self.idle_ticks >= IDLE_TICKS {
                return Step::Apply {
                    version: v,
                    forced: false,
                };
            }
            if now_s.saturating_sub(self.waiting_since_s) >= IDLE_WAIT_MAX_S {
                return Step::Apply {
                    version: v,
                    forced: true,
                };
            }
            return Step::Nothing;
        }
        if now_s >= self.next_check_s {
            return Step::Check;
        }
        Step::Nothing
    }

    fn backoff(&mut self, now_s: u64) {
        let every = CHECK_EVERY_S
            .saturating_mul(1 << self.failures.min(8))
            .min(CHECK_MAX_S);
        self.next_check_s = now_s + every;
    }

    /// 확인 결과 — `Ok(Some(판))` 새 판, `Ok(None)` 없음(또는 건너뛸 판), `Err` 실패.
    pub fn checked(&mut self, now_s: u64, result: Result<Option<String>, ()>) {
        match result {
            Ok(found) => {
                self.failures = 0;
                if found.is_some() && self.available.is_none() {
                    self.waiting_since_s = now_s;
                    self.idle_ticks = 0;
                }
                self.available = found;
            }
            Err(()) => self.failures += 1,
        }
        self.backoff(now_s);
    }

    /// 바꾸기가 실패했다 — 다음 확인 때 다시 본다(되풀이 실패면 간격이 늘어난다).
    pub fn failed(&mut self, now_s: u64) {
        self.available = None;
        self.failures += 1;
        self.backoff(now_s);
    }
}

fn jitter_s() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::from(d.subsec_nanos()))
        .unwrap_or(0);
    (nanos ^ u64::from(std::process::id())) % 240
}

// ---- 서버에 알리기(`upgrade.progress`) ----

/// 서버에 낼 한 줄. `saved` 면 상태 파일의 쪽지에서 온 것 — 보낸 뒤 쪽지를 지운다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub stage: &'static str,
    pub from: Option<String>,
    pub to: Option<String>,
    pub error: Option<&'static str>,
    pub saved: bool,
}

impl Report {
    fn live(
        stage: &'static str,
        from: &str,
        to: Option<&str>,
        error: Option<&'static str>,
    ) -> Self {
        Self {
            stage,
            from: Some(from.to_string()),
            to: to.map(str::to_string),
            error,
            saved: false,
        }
    }

    pub fn frame(&self) -> OperatorToServerFrame {
        let s = |v: &Option<String>| v.as_ref().map(|v| Some(json!(v)));
        OperatorToServerFrame::UpgradeProgress {
            stage: json!(self.stage),
            from: s(&self.from),
            to: s(&self.to),
            error: self.error.map(|e| Some(json!(e))),
        }
    }
}

/// 다시 뜬 프로세스가 쪽지를 낼지 정한다(순수). `None` 은 낼 것이 아니니 지워라.
pub fn report_of(note: &Note, current: &str) -> Option<Report> {
    // 성공 쪽지는 그 판으로 떠 있을 때만 참이다(그 사이 되돌렸거나 손으로 다른 판을 깔았으면 버린다).
    if note.stage == NoteStage::Healthy && note.to != current {
        return None;
    }
    Some(Report {
        stage: note.stage.wire(),
        from: Some(note.from.clone()),
        to: Some(note.to.clone()),
        error: note.error,
        saved: true,
    })
}

const OUTBOX_MAX: usize = 16;

/// 아직 못 보낸 줄 — 서버와 끊겨 있으면 쌓아 두고 붙으면 차례로 낸다(넘치면 오래된 것부터 버린다).
#[derive(Debug, Default)]
pub struct Outbox(VecDeque<Report>);

impl Outbox {
    pub fn push(&mut self, r: Report) {
        if self.0.len() >= OUTBOX_MAX {
            self.0.pop_front();
        }
        self.0.push_back(r);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// 앞에서부터 보낸다. `send` 가 false 면(안 붙어 있다) 거기서 멈춘다. 보낸 줄은 `sent` 로 알린다.
    pub fn flush(
        &mut self,
        send: &dyn Fn(&OperatorToServerFrame) -> bool,
        sent: &mut dyn FnMut(&Report),
    ) {
        while let Some(r) = self.0.front() {
            if !send(&r.frame()) {
                return;
            }
            sent(r);
            self.0.pop_front();
        }
    }
}

/// 서버로 보내는 길 — 큐에 넣었으면 true, 안 붙어 있으면 false.
pub type SendFrame = Box<dyn Fn(&OperatorToServerFrame) -> bool + Send>;

struct Reporter {
    out: Outbox,
    send: SendFrame,
    exe: PathBuf,
    instance: String,
}

impl Reporter {
    fn say(&mut self, r: Report) {
        self.out.push(r);
        self.flush();
    }

    fn flush(&mut self) {
        let (exe, instance) = (&self.exe, &self.instance);
        self.out.flush(&*self.send, &mut |r| {
            if r.saved {
                let mut state = read_state(exe);
                if state.notes.remove(instance).is_some() {
                    let _ = write_state(exe, &state);
                }
            }
        });
    }

    /// 이 인스턴스의 쪽지(성공·되돌림)를 꺼내 큐에 넣는다. 낼 것이 아닌 쪽지는 지운다.
    fn pick_up_note(&mut self, current: &str) {
        let mut state = read_state(&self.exe);
        let Some(note) = state.notes.get(&self.instance) else {
            return;
        };
        match report_of(note, current) {
            Some(r) => self.say(r),
            None => {
                state.notes.remove(&self.instance);
                let _ = write_state(&self.exe, &state);
            }
        }
    }

    /// 끝내기 직전 — 재기동을 알리고, 큐가 비었으면 링크가 내보낼 틈을 준다.
    fn say_restart_then_wait(&mut self, from: &str, to: &str) {
        self.say(Report::live("restart", from, Some(to), None));
        if self.out.is_empty() {
            std::thread::sleep(RESTART_GRACE);
        }
    }
}

/// 다시 뜬 뒤 낼 성공 쪽지를 적는다(이미 다른 쪽지가 있으면 덮는다).
fn leave_healthy_note(state: &mut State, instance: &str, from: &str, to: &str) {
    put_note(
        &mut state.notes,
        instance,
        Note {
            stage: NoteStage::Healthy,
            from: from.to_string(),
            to: to.to_string(),
            error: None,
        },
    );
}

/// 루프를 띄운다. `turns_in_use` 는 지금 도는 턴의 수, `log` 는 오퍼레이터 로그, `root` 는 이 `serve` 의 커뮤니티 뿌리,
/// `send` 는 서버 링크로 프레임을 내는 길이다.
///
/// 바꾸는 데 성공하면 이 함수가 **프로세스를 끝낸다**(exit 0) — 감독이 새 바이너리로 다시 띄운다.
#[cfg(unix)]
pub fn spawn(
    mode: Mode,
    root: &str,
    turns_in_use: Box<dyn Fn() -> usize + Send>,
    log: Box<dyn Fn(&str) + Send>,
    send: SendFrame,
) {
    match mode {
        Mode::Off(why) => {
            log(&format!("자동 업데이트 꺼짐 — {why}"));
            return;
        }
        Mode::Notify => log(
            "자동 업데이트: 감독(systemd) 아래가 아니라 스스로 바꾸지 않는다 — 새 판이 나오면 알린다 \
             (다시 띄워 주는 것이 있으면 --auto-update)",
        ),
        Mode::On => log(&format!(
            "자동 업데이트 켬 — {}분마다 확인, 도는 턴이 없을 때 바꾸고 다시 뜬다(끄기: --no-auto-update 또는 {ENV_SWITCH}=off)",
            CHECK_EVERY_S / 60
        )),
    }
    let (exe, runner) = match update::self_paths() {
        Ok(p) => p,
        Err(e) => {
            log(&format!("자동 업데이트 꺼짐 — {e}"));
            return;
        }
    };
    let mut rep = Reporter {
        out: Outbox::default(),
        send,
        exe: exe.clone(),
        instance: instance_key(root),
    };
    let _ = std::thread::Builder::new()
        .name("auto-update".into())
        .spawn(move || {
            let started = std::time::Instant::now();
            let current = update::current_version();
            let platform = update::platform_key(std::env::consts::OS, std::env::consts::ARCH);
            let mut sched = Schedule::new(mode, jitter_s());
            let mut manifest: Option<update::Manifest> = None;
            let mut healthy = false;
            let mut picked_up = false;
            let mut signature_said = false;
            loop {
                std::thread::sleep(TICK);
                let now = started.elapsed().as_secs();
                if !picked_up && now >= REPORT_AFTER_S {
                    picked_up = true;
                    rep.pick_up_note(current);
                }
                // 끊겨 있어 못 낸 줄은 붙은 뒤의 주기에 낸다.
                rep.flush();
                if !healthy && now >= HEALTHY_AFTER_S {
                    healthy = true;
                    let state = read_state(&exe);
                    if state.pending.is_some() {
                        let _ = write_state(
                            &exe,
                            &State {
                                pending: None,
                                ..state
                            },
                        );
                    }
                }
                match sched.step(now, turns_in_use()) {
                    Step::Nothing => {}
                    Step::Check => {
                        let skip = read_state(&exe).skip;
                        match update::probe_latest(current) {
                            Ok(Some(m)) if skip.as_deref() == Some(m.version.as_str()) => {
                                manifest = None;
                                sched.checked(now, Ok(None));
                            }
                            Ok(found) => {
                                signature_said = false;
                                sched.checked(now, Ok(found.as_ref().map(|m| m.version.clone())));
                                manifest = found;
                            }
                            Err((kind, e)) => {
                                log(&format!("자동 업데이트: 확인 실패 — {e}"));
                                // 서명·목록이 틀린 것은 서버에도 알린다(되풀이돼도 한 번). 받지 못한 것은 알리지 않는다.
                                if kind == update::ProbeFail::Verify && !signature_said {
                                    signature_said = true;
                                    rep.say(Report::live(
                                        "failed",
                                        current,
                                        None,
                                        Some(ERR_SIGNATURE),
                                    ));
                                }
                                sched.checked(now, Err(()));
                            }
                        }
                    }
                    Step::Notify(v) => log(&format!(
                        "자동 업데이트: 새 판 {v} 이 있다(지금 {current}) — `update` 뒤 다시 띄워라"
                    )),
                    Step::Apply { version, forced } => {
                        let Some(m) = manifest.as_ref().filter(|m| m.version == version) else {
                            sched.failed(now);
                            continue;
                        };
                        // 같은 바이너리를 쓰는 다른 `serve` 가 이미 바꿨으면 받지 않고 다시 뜨기만 한다.
                        if update::on_disk_is(&exe, &m.version) {
                            log(&format!(
                                "자동 업데이트: 디스크의 바이너리가 이미 {} 이다 — 끝내고 새 판으로 다시 뜬다",
                                m.version
                            ));
                            let mut state = read_state(&exe);
                            leave_healthy_note(&mut state, &rep.instance, current, &m.version);
                            let _ = write_state(&exe, &state);
                            rep.say_restart_then_wait(current, &m.version);
                            std::process::exit(0);
                        }
                        if forced {
                            log(&format!(
                                "자동 업데이트: {}분을 기다려도 턴이 비지 않았다 — 지금 바꾼다",
                                IDLE_WAIT_MAX_S / 60
                            ));
                        }
                        let to = Some(m.version.as_str());
                        let mut stage = |s: &'static str| rep.say(Report::live(s, current, to, None));
                        stage("download");
                        let done = (|| {
                            let got =
                                update::download_latest_files(m, &platform, runner.is_some())
                                    .map_err(|e| (ERR_DOWNLOAD, e))?;
                            stage("verify");
                            let files = got.verify().map_err(|e| (ERR_VERIFY, e))?;
                            stage("unpack");
                            update::apply(&m.version, &exe, runner.as_deref(), &files)
                                .map_err(|e| (ERR_INSTALL, e))
                        })();
                        match done {
                            Ok(_) => {
                                let before = read_state(&exe);
                                let mut state = State {
                                    pending: Some(Pending {
                                        from: current.to_string(),
                                        to: m.version.clone(),
                                        runner: runner.is_some(),
                                        starts: BTreeMap::new(),
                                    }),
                                    skip: before.skip,
                                    notes: before.notes,
                                };
                                leave_healthy_note(&mut state, &rep.instance, current, &m.version);
                                if let Err(e) = write_state(&exe, &state) {
                                    log(&format!("자동 업데이트: {e}"));
                                }
                                log(&format!(
                                    "자동 업데이트: {current} → {} 로 바꿨다 — 끝내고 새 판으로 다시 뜬다",
                                    m.version
                                ));
                                rep.say_restart_then_wait(current, &m.version);
                                std::process::exit(0);
                            }
                            Err((why, e)) => {
                                // 오류 글은 이 기기의 로그에만 — 서버에는 정해 둔 까닭만 간다.
                                log(&format!("자동 업데이트: 바꾸지 못했다 — {e}"));
                                rep.say(Report::live("failed", current, to, Some(why)));
                                sched.failed(now);
                            }
                        }
                    }
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decide_modes() {
        assert_eq!(decide("bundle", true, None, true, false, false), Mode::On);
        // 감독이 없으면 알리기만 — `--auto-update` 로 바꾸게 한다.
        assert_eq!(
            decide("bundle", true, None, false, false, false),
            Mode::Notify
        );
        assert_eq!(decide("bundle", true, None, false, false, true), Mode::On);
        // 끄는 길이 켜는 길보다 먼저다.
        for off in ["off", "OFF", "0", "false", " no "] {
            assert!(matches!(
                decide("bundle", true, Some(off), true, false, true),
                Mode::Off(_)
            ));
        }
        assert!(matches!(
            decide("bundle", true, None, true, true, true),
            Mode::Off(_)
        ));
        assert_eq!(
            decide("bundle", true, Some("on"), true, false, false),
            Mode::On
        );
        // 앱 번들·개발 빌드·키 없는 빌드는 어떤 플래그로도 켜지지 않는다.
        for kind in ["app", "dev"] {
            assert!(matches!(
                decide(kind, true, None, true, false, true),
                Mode::Off(_)
            ));
        }
        assert!(matches!(
            decide("bundle", false, None, true, false, true),
            Mode::Off(_)
        ));
    }

    #[test]
    fn schedule_checks_then_waits_for_idle() {
        let mut s = Schedule::new(Mode::On, 10);
        assert_eq!(s.step(FIRST_CHECK_S + 9, 0), Step::Nothing);
        assert_eq!(s.step(FIRST_CHECK_S + 10, 0), Step::Check);
        s.checked(200, Ok(None));
        assert_eq!(s.step(200 + CHECK_EVERY_S - 1, 0), Step::Nothing);
        assert_eq!(s.step(200 + CHECK_EVERY_S, 3), Step::Check);
        s.checked(2000, Ok(Some("1.2.4".into())));
        // 턴이 도는 동안은 기다린다. 한 번 빈 것으로는 바꾸지 않는다.
        assert_eq!(s.step(2015, 2), Step::Nothing);
        assert_eq!(s.step(2030, 0), Step::Nothing);
        assert_eq!(s.step(2045, 1), Step::Nothing);
        assert_eq!(s.step(2060, 0), Step::Nothing);
        assert_eq!(
            s.step(2075, 0),
            Step::Apply {
                version: "1.2.4".into(),
                forced: false
            }
        );
    }

    #[test]
    fn schedule_forces_after_long_wait_and_backs_off_on_failure() {
        let mut s = Schedule::new(Mode::On, 0);
        s.checked(100, Ok(Some("1.2.4".into())));
        assert_eq!(s.step(100 + IDLE_WAIT_MAX_S - 1, 5), Step::Nothing);
        assert_eq!(
            s.step(100 + IDLE_WAIT_MAX_S, 5),
            Step::Apply {
                version: "1.2.4".into(),
                forced: true
            }
        );
        // 실패하면 내려놓고, 다음 확인은 간격을 늘려 잡는다.
        let t = 100 + IDLE_WAIT_MAX_S;
        s.failed(t);
        assert_eq!(s.step(t + CHECK_EVERY_S, 0), Step::Nothing);
        assert_eq!(s.step(t + 2 * CHECK_EVERY_S, 0), Step::Check);
        s.checked(t + 2 * CHECK_EVERY_S, Err(()));
        assert_eq!(s.step(t + 5 * CHECK_EVERY_S, 0), Step::Nothing);
        assert_eq!(s.step(t + 6 * CHECK_EVERY_S, 0), Step::Check);
        // 간격은 상한을 넘지 않고, 성공하면 처음 간격으로 돌아온다.
        for _ in 0..20 {
            s.checked(0, Err(()));
        }
        assert_eq!(s.step(CHECK_MAX_S, 0), Step::Check);
        s.checked(0, Ok(None));
        assert_eq!(s.step(CHECK_EVERY_S, 0), Step::Check);
    }

    #[test]
    fn notify_mode_never_applies_and_says_it_once() {
        let mut s = Schedule::new(Mode::Notify, 0);
        s.checked(100, Ok(Some("1.2.4".into())));
        assert_eq!(s.step(115, 0), Step::Notify("1.2.4".into()));
        assert_eq!(s.step(130, 0), Step::Nothing);
        s.checked(5000, Ok(Some("1.2.4".into())));
        assert_eq!(s.step(5015, 0), Step::Nothing);
        s.checked(9000, Ok(Some("1.2.5".into())));
        assert_eq!(s.step(9015, 0), Step::Notify("1.2.5".into()));
    }

    const ME: &str = "00112233aabbccdd";
    const OTHER: &str = "ffeeddcc00112233";

    fn pending_of(starts: &[(&str, u64)]) -> State {
        State {
            pending: Some(Pending {
                from: "1.2.3".into(),
                to: "1.2.4".into(),
                runner: true,
                starts: starts.iter().map(|(k, n)| (k.to_string(), *n)).collect(),
            }),
            skip: None,
            notes: BTreeMap::new(),
        }
    }

    fn pending(starts: u64) -> State {
        pending_of(&[(ME, starts)])
    }

    #[test]
    fn start_counts_then_rolls_back() {
        assert_eq!(
            on_start(&State::default(), "1.2.4", ME),
            StartVerdict::Go(None)
        );
        // 지켜보는 판으로 뜰 때마다 센다.
        assert_eq!(
            on_start(&pending_of(&[]), "1.2.4", ME),
            StartVerdict::Go(Some(pending(1)))
        );
        assert_eq!(
            on_start(&pending(MAX_STARTS - 1), "1.2.4", ME),
            StartVerdict::Go(Some(pending(MAX_STARTS)))
        );
        // 인스턴스마다 따로 센다 — 여러 커뮤니티가 차례로 다시 뜨는 것은 죽기를 되풀이하는 것이 아니다.
        assert_eq!(
            on_start(&pending(MAX_STARTS), "1.2.4", OTHER),
            StartVerdict::Go(Some(pending_of(&[(ME, MAX_STARTS), (OTHER, 1)])))
        );
        // 상한을 채우고 또 뜨면 되돌리고 그 판을 건너뛴다.
        match on_start(&pending(MAX_STARTS), "1.2.4", ME) {
            StartVerdict::RollBack { pending: p, next } => {
                assert_eq!(p.from, "1.2.3");
                assert_eq!(
                    next,
                    State {
                        pending: None,
                        skip: Some("1.2.4".into()),
                        notes: BTreeMap::new(),
                    }
                );
            }
            other => panic!("{other:?}"),
        }
        // 다른 판으로 떴으면(되돌린 뒤·손 설치) 표지만 지운다.
        assert_eq!(
            on_start(&pending(MAX_STARTS), "1.2.3", ME),
            StartVerdict::Go(Some(State::default()))
        );
    }

    #[test]
    fn state_round_trips_and_ignores_garbage() {
        let s = State {
            pending: pending(2).pending,
            skip: Some("1.2.2".into()),
            notes: [
                (ME.to_string(), note(NoteStage::Healthy, None)),
                (
                    OTHER.to_string(),
                    note(NoteStage::Failed, Some(ERR_ROLLBACK)),
                ),
            ]
            .into(),
        };
        assert_eq!(parse_state(&state_json(&s)), s);
        // 쪽지의 까닭은 정해 둔 낱말만 읽는다 — 파일에 적힌 다른 글·모르는 단계·판 꼴이 아닌 값은 서버로 가지 않는다.
        let odd = format!(
            r#"{{"notes":{{"{ME}":{{"stage":"failed","from":"1.2.3","to":"1.2.4","error":"/home/u/secret"}},"{OTHER}":{{"stage":"download","from":"1.2.3","to":"1.2.4"}},"../x":{{"stage":"healthy","from":"1.2.3","to":"1.2.4"}}}}}}"#
        );
        assert_eq!(
            parse_state(&odd).notes,
            [(ME.to_string(), note(NoteStage::Failed, None))].into()
        );
        let bad_version = format!(
            r#"{{"notes":{{"{ME}":{{"stage":"healthy","from":"1.2.3","to":"../../x"}}}}}}"#
        );
        assert!(parse_state(&bad_version).notes.is_empty());
        assert_eq!(
            parse_state(&state_json(&State::default())),
            State::default()
        );
        for bad in [
            "",
            "not json",
            "[]",
            r#"{"pending":{"from":"1.2.3"}}"#,
            r#"{"pending":{"from":"../x","to":"1.2.4"},"skip":"x"}"#,
        ] {
            assert_eq!(parse_state(bad), State::default(), "{bad}");
        }
        // 열쇠 꼴이 아닌 인스턴스 줄은 버린다.
        let odd = r#"{"pending":{"from":"1.2.3","to":"1.2.4","runner":true,"starts":{"../x":9,"00112233aabbccdd":2}}}"#;
        assert_eq!(parse_state(odd), pending(2));
        assert_eq!(instance_key("/home/u/.harkroom-agent/c/abcd1234").len(), 16);
        assert!(instance_key_ok(&instance_key("x")));
    }

    fn note(stage: NoteStage, error: Option<&'static str>) -> Note {
        Note {
            stage,
            from: "1.2.3".into(),
            to: "1.2.4".into(),
            error,
        }
    }

    #[test]
    fn notes_survive_start_and_become_reports() {
        // 뜰 때의 판정은 쪽지를 건드리지 않는다(세기·표지 지우기·되돌림 모두).
        let mut s = pending(1);
        s.notes.insert(ME.into(), note(NoteStage::Healthy, None));
        for (state, current) in [(&s, "1.2.4"), (&s, "1.2.3")] {
            match on_start(state, current, ME) {
                StartVerdict::Go(Some(next)) => assert_eq!(next.notes, s.notes),
                other => panic!("{other:?}"),
            }
        }
        let mut full = pending(MAX_STARTS);
        full.notes = s.notes.clone();
        match on_start(&full, "1.2.4", ME) {
            StartVerdict::RollBack { next, .. } => assert_eq!(next.notes, s.notes),
            other => panic!("{other:?}"),
        }
        // 성공 쪽지는 그 판으로 떠 있을 때만 낸다.
        let r = report_of(&note(NoteStage::Healthy, None), "1.2.4").unwrap();
        assert_eq!(
            serde_json::to_value(r.frame()).unwrap(),
            json!({"type": "upgrade.progress", "stage": "healthy", "from": "1.2.3", "to": "1.2.4"})
        );
        assert!(r.saved);
        assert_eq!(report_of(&note(NoteStage::Healthy, None), "1.2.3"), None);
        // 되돌림은 이전 판으로 떠서 낸다.
        let r = report_of(&note(NoteStage::RolledBack, None), "1.2.3").unwrap();
        assert_eq!(r.stage, "rolled_back");
        let r = report_of(&note(NoteStage::Failed, Some(ERR_ROLLBACK)), "1.2.4").unwrap();
        assert_eq!(
            serde_json::to_value(r.frame()).unwrap(),
            json!({"type": "upgrade.progress", "stage": "failed", "from": "1.2.3", "to": "1.2.4", "error": ERR_ROLLBACK})
        );
        // 쪽지는 인스턴스 수 상한을 넘겨 쌓지 않는다(이미 있는 인스턴스는 덮는다).
        let mut notes = BTreeMap::new();
        for i in 0..NOTES_MAX + 3 {
            put_note(
                &mut notes,
                &format!("{i:016x}"),
                note(NoteStage::Healthy, None),
            );
        }
        assert_eq!(notes.len(), NOTES_MAX);
        put_note(
            &mut notes,
            &format!("{:016x}", 0),
            note(NoteStage::RolledBack, None),
        );
        assert_eq!(notes[&format!("{:016x}", 0)].stage, NoteStage::RolledBack);
    }

    #[test]
    fn outbox_holds_until_the_link_takes_it() {
        let up = std::cell::Cell::new(false);
        let wire = std::cell::RefCell::new(Vec::new());
        let send = |f: &OperatorToServerFrame| {
            if up.get() {
                wire.borrow_mut().push(serde_json::to_value(f).unwrap());
            }
            up.get()
        };
        let mut out = Outbox::default();
        let mut acked = Vec::new();
        out.push(Report::live("download", "1.2.3", Some("1.2.4"), None));
        out.push(Report::live(
            "failed",
            "1.2.3",
            Some("1.2.4"),
            Some(ERR_DOWNLOAD),
        ));
        out.push(report_of(&note(NoteStage::Healthy, None), "1.2.4").unwrap());
        // 끊겨 있으면 아무것도 나가지 않고 남는다.
        out.flush(&send, &mut |r| acked.push(r.stage));
        assert!(wire.borrow().is_empty() && !out.is_empty());
        // 붙으면 넣은 차례대로 나가고, 나간 줄만 알린다.
        up.set(true);
        out.flush(&send, &mut |r| acked.push(r.stage));
        assert!(out.is_empty());
        assert_eq!(acked, ["download", "failed", "healthy"]);
        assert_eq!(
            wire.borrow()[1],
            json!({"type": "upgrade.progress", "stage": "failed", "from": "1.2.3", "to": "1.2.4", "error": ERR_DOWNLOAD})
        );
        // 판을 모르는 실패(서명)는 `to` 없이 나간다.
        assert_eq!(
            serde_json::to_value(
                Report::live("failed", "1.2.3", None, Some(ERR_SIGNATURE)).frame()
            )
            .unwrap(),
            json!({"type": "upgrade.progress", "stage": "failed", "from": "1.2.3", "error": ERR_SIGNATURE})
        );
        // 넘치면 오래된 것부터 버린다.
        up.set(false);
        for _ in 0..OUTBOX_MAX + 2 {
            out.push(Report::live("verify", "1.2.3", Some("1.2.4"), None));
        }
        out.push(Report::live("restart", "1.2.3", Some("1.2.4"), None));
        assert_eq!(out.0.len(), OUTBOX_MAX);
        assert_eq!(out.0.back().unwrap().stage, "restart");
    }

    #[cfg(unix)]
    #[test]
    fn rollback_leaves_a_note_and_the_reporter_clears_it_once_sent() {
        let d = std::env::temp_dir().join(format!("hk-auto-update-note-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("op");
        std::fs::write(&exe, b"new").unwrap();
        // 보관본이 없으면 되돌리지 못한다 — 실패 쪽지가 남고 이 판으로 계속 간다.
        write_state(&exe, &pending(MAX_STARTS)).unwrap();
        // `check_start` 는 구운 판과 맞춰 보므로, 지켜보는 판을 지금 판으로 둔다.
        let mut st = pending(MAX_STARTS);
        st.pending.as_mut().unwrap().to = update::current_version().to_string();
        if update::parse_version(update::current_version()).is_some() {
            write_state(&exe, &st).unwrap();
            assert!(!check_start(&exe, None, ME, &|_| {}));
            let n = &read_state(&exe).notes[ME];
            assert_eq!((n.stage, n.error), (NoteStage::Failed, Some(ERR_ROLLBACK)));
            // 보관본이 있으면 되돌리고 되돌림 쪽지를 남긴다.
            std::fs::write(update::prev_path(&exe).unwrap(), b"old").unwrap();
            write_state(&exe, &st).unwrap();
            assert!(check_start(&exe, None, ME, &|_| {}));
            assert_eq!(std::fs::read(&exe).unwrap(), b"old");
            assert_eq!(read_state(&exe).notes[ME].stage, NoteStage::RolledBack);
        } else {
            let mut s = State::default();
            put_note(&mut s.notes, ME, note(NoteStage::RolledBack, None));
            write_state(&exe, &s).unwrap();
        }
        // 다시 뜬 프로세스: 끊겨 있으면 쪽지가 남고, 보낸 뒤에야 지운다.
        let up = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let link = std::sync::Arc::clone(&up);
        let mut rep = Reporter {
            out: Outbox::default(),
            send: Box::new(move |_| link.load(std::sync::atomic::Ordering::SeqCst)),
            exe: exe.clone(),
            instance: ME.into(),
        };
        rep.pick_up_note("0.0.1");
        assert!(read_state(&exe).notes.contains_key(ME) && !rep.out.is_empty());
        up.store(true, std::sync::atomic::Ordering::SeqCst);
        rep.flush();
        assert!(rep.out.is_empty() && read_state(&exe).notes.is_empty());
        // 그 판이 아닌 성공 쪽지는 내지 않고 지운다.
        let mut s = State::default();
        put_note(&mut s.notes, ME, note(NoteStage::Healthy, None));
        write_state(&exe, &s).unwrap();
        rep.pick_up_note("9.9.9");
        assert!(rep.out.is_empty() && read_state(&exe).notes.is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn state_file_is_written_beside_the_binary() {
        let d = std::env::temp_dir().join(format!("hk-auto-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let exe = d.join("op");
        assert_eq!(read_state(&exe), State::default());
        write_state(&exe, &pending(1)).unwrap();
        assert_eq!(read_state(&exe), pending(1));
        let names: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from(STATE_FILE)]);
        // 너무 큰 파일은 읽지 않는다.
        std::fs::write(d.join(STATE_FILE), vec![b' '; STATE_MAX_BYTES as usize + 1]).unwrap();
        assert_eq!(read_state(&exe), State::default());
        let _ = std::fs::remove_dir_all(&d);
    }
}
