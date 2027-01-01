//! 되돌리기 어려운 명령 가려내기 — 표([`Table`])를 읽어 명령 한 줄에 **물을 것인지** 답한다. 지금은 오퍼레이터의 `turn_command_look` 이 불러 **적기만** 한다.
//!
//! - 표의 정본은 서버에 하나 있다(`harkroom-server` 의 `core/hard_to_undo.json`). 이 crate 는 읽는 법과 판정만 두고 표를 품지 않는다 —
//!   표가 바뀌어도 앱을 새로 깔지 않게, 쓰는 쪽은 서버가 준 표를 [`Table::parse`] 로 읽는다.
//! - 표가 없거나 하나라도 이상하면 **묻는다**([`Why::NoTable`]). 물을지 비워 둔 줄(`"ask": null`)도 정할 때까지 묻는다.
//! - 답은 셋이다. [`Answer::Unread`] 는 「다 읽지 못했고 위험한 낱말도 안 보인다」이지 괜찮다는 뜻이 아니다 — 하네스의 검사를 그대로 둔다.
//! - [`Answer::Clear`] 도 허락이 아니다. 이 판정은 묻는 것을 더할 뿐, 있던 검사를 대신하지 않는다.
//! - [`Verdict`] 에는 명령의 글자를 싣지 않는다(비밀값이 섞인다). 줄 이름과 갈래만 남는다.
//!
//! 낱말만 보지 않고 대상도 본다: 지우는 폴더가 이 턴이 만든 것인지, 바꾸는 DB·클러스터·볼륨이 확인된 시험용인지. 그 사실은
//! [`Scene`] 으로 받는다 — **부르는 쪽이 스스로 확인한 것만** 넣고, 에이전트가 말한 값은 넣지 않는다. 모르면 비워 두고, 비면 묻는다.

use crate::shell_scan::{Join, LEAD, Piece, Scan, Word, scan};
use serde::{Deserialize, Deserializer};
use std::collections::{BTreeMap, HashSet};
use std::rc::Rc;

/// 이보다 긴 줄은 읽지 않고 묻는다.
const MAX_LINE: usize = 64 * 1024;
/// 한 번의 판정이 훑는 양(글자 + 낱말마다 [`WORD_COST`]). 넘으면 그만 읽고 묻는다 — 시각이 아니라 양으로 재야 답이 기기마다 같다.
const MAX_WORK: usize = 1_000_000;
const WORD_COST: usize = 16;
/// 있을 수 있는 폴더를 이만큼까지만 따라간다. 넘으면 모름이다.
const MAX_CWDS: usize = 16;
/// 줄 안의 줄(`sh -c`·`$( )`)을 따라 들어가는 깊이.
const MAX_DEPTH: usize = 6;
/// `$(mktemp -d)` 를 담은 변수의 값 — 셸 글자로는 나올 수 없는 표지다.
const FRESH: &str = "\u{0}fresh";
/// 줄에 없는 인자(`xargs` 가 붙이는 것)가 들어올 자리.
const LATER: &str = "\u{1}";
/// 줄에 없는 인자는 몇 개일지 모른다 — 하나는 앞 옵션의 값이 될 수 있어 둘을 붙인다.
const LATER_ARGS: usize = 2;
const MAX_MARKS: usize = 8;
/// 닫는 말의 짝을 이만큼 안쪽까지만 찾는다. 못 찾으면 묶음이 더 이어진 것으로 본다.
const MAX_NEST: usize = 256;
/// 이름이 몇 개일지 모르는 인자(`*`·`xargs` 가 붙이는 것)가 있다.
const MANY: &str = "names:many";
/// 브랜치 이름일 수 없는, 파일이 분명한 인자가 있다.
const FILES: &str = "names:files";
/// 줄만 보고는 무엇인지 모르는 인자(변수가 든 주소)가 있다.
const OPEN: &str = "names:open";
/// 받는 쪽이 다른 기기다(`scp a 기기:b`).
const REMOTE: &str = "to:remote";
/// `종류/이름` 이 둘 이상이다 — 첫째만 보고 괜찮다고 할 수 없다.
const SEVERAL: &str = "names:several";
/// 표의 위험한 낱말이 보인다. `none` 에 적으면 그 줄은 이때 걸리지 않고, 대신 묻는다.
const DANGER: &str = "words:danger";

/// 한 줄이 보는 대상.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    /// 대상을 가리지 않는다.
    Any,
    /// 폴더 — 모두 이 턴이 만든 것이면 걸리지 않는다.
    Path,
    /// DB — 확인된 시험용(`db:호스트:포트`)이면 걸리지 않는다.
    Db,
    /// 클러스터 — 확인된 시험용(`kube:컨텍스트`)이거나 `except` 의 자원이면 걸리지 않는다.
    Kube,
    /// 컨테이너 — 모두 확인된 시험용(`container:이름`)이면 걸리지 않는다.
    Container,
    /// 볼륨 — 모두 확인된 시험용(`volume:이름`)이면 걸리지 않는다.
    Volume,
    /// compose 묶음 — 확인된 시험용(`compose:이름`)이면 걸리지 않는다.
    Compose,
    /// 주소 — 모두 이 기기면 걸리지 않는다.
    Url,
    /// 우리 것인 공개 저장소.
    RepoOwnPublic,
    /// 남의 공개 저장소.
    RepoOtherPublic,
}

/// 폴더를 읽는 자리.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Paths {
    /// 옵션이 아닌 인자 전부.
    #[default]
    All,
    /// 첫 옵션 앞의 인자들.
    Leading,
    /// 마지막 인자.
    Last,
    /// 지금 폴더와, 따로 적은 인자들.
    Cwd,
    /// 지금 폴더가 든 저장소 전체.
    Repo,
}

/// `ask` 는 비워 둘 수 있지만(`null`) 빠뜨릴 수는 없다.
fn present<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    Option::<bool>::deserialize(d)
}

/// 표의 한 줄. `programs`·`sub`·`any` 를 모두 채우고 `none` 이 없으며 대상이 맞으면 걸린다.
///
/// 낱말 꼴: `a|b` 는 어느 하나, 앞뒤의 `*` 는 아무 글자. `sub` 는 옵션이 아닌 인자에 이 차례로 나오면 된다.
/// `any` 에는 낱말 말고 `method:POST`(요청의 방법)·[`MANY`]·[`REMOTE`] 도 적을 수 있다.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rule {
    pub id: String,
    pub kind: String,
    #[serde(default)]
    programs: Vec<String>,
    #[serde(default)]
    sub: Vec<String>,
    /// `sub` 가 맨 앞에서부터 이 차례여야 한다(`docker push` 이지 `docker exec c git push` 가 아니다).
    #[serde(default)]
    lead: bool,
    #[serde(default)]
    any: Vec<String>,
    #[serde(default)]
    none: Vec<String>,
    /// 명령에 적힌 글에서 찾을 말(하나라도).
    #[serde(default)]
    sql: Vec<String>,
    /// 명령 글자가 아니라 부르는 쪽이 확인해 준 사실([`Scene::facts`])로 걸리는 줄.
    #[serde(default)]
    fact: Option<String>,
    pub target: Target,
    #[serde(default)]
    paths: Paths,
    #[serde(default)]
    except: Vec<String>,
    /// 물을지. `null` 은 아직 정하지 않음 — 정할 때까지 묻는다.
    #[serde(deserialize_with = "present")]
    pub ask: Option<bool>,
}

/// 뒤에 다른 명령을 받아 실행하는 프로그램.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Wrapper {
    program: String,
    #[serde(default)]
    sub: Option<String>,
    /// 인자 글을 셸 줄로도 읽는다.
    #[serde(default)]
    line: bool,
    /// 다른 기기·컨테이너에서 실행한다 — 이 턴이 만든 폴더라는 근거가 통하지 않는다.
    #[serde(default)]
    remote: bool,
}

/// 읽기만 하는 것으로 아는 명령. 여기 없고 걸린 줄도 없으면 [`Answer::Unread`] 다.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Reader {
    programs: Vec<String>,
    /// 옵션이 아닌 인자가 맨 앞에서부터 이 차례여야 한다.
    #[serde(default)]
    sub: Vec<String>,
    /// 이 옵션이 하나라도 있으면 읽기만 하는 것이 아니다.
    #[serde(default)]
    unless: Vec<String>,
    /// 적힌 글에 이 말이 있으면 읽기만 하는 것이 아니다.
    #[serde(default)]
    unless_words: Vec<String>,
}

/// 되돌리기 어려운 것의 표.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Table {
    version: u32,
    kinds: Vec<String>,
    pub rules: Vec<Rule>,
    wrappers: Vec<Wrapper>,
    shells: Vec<String>,
    interpreters: Vec<String>,
    input_files: BTreeMap<String, Vec<String>>,
    /// 다음 낱말을 값으로 받는 옵션. 열쇠가 `git push` 처럼 두 낱말이면 그 하위 명령 뒤에서만이다.
    valued: BTreeMap<String, Vec<String>>,
    /// 하위 명령 앞에서만 값을 받는 옵션(`docker compose -f 파일 rm -f`).
    valued_first: BTreeMap<String, Vec<String>>,
    /// 값을 받지 않는 것으로 아는 긴 옵션. 여기 없는 긴 옵션 바로 뒤의 말은 그 옵션의 값일 수 있어 빼 주는 말로 치지 않는다.
    alone: BTreeMap<String, Vec<String>>,
    /// DB 클라이언트에서 접속할 곳도 하는 일도 바꾸지 않는 것으로 아는 긴 옵션. 열쇠에 있는 프로그램은 이 밖의 긴 옵션이 있으면 봐주지 않는다.
    plain_options: BTreeMap<String, Vec<String>>,
    local_hosts: Vec<String>,
    readers: Vec<Reader>,
    /// 사람이 읽을 글을 받는 옵션 — 그 값에서는 위험한 낱말을 찾지 않는다.
    prose: BTreeMap<String, Vec<String>>,
    /// 명령의 대상을 바꾸는 환경 변수. 줄에 나오면 적힌 대상을 믿지 않는다.
    steer: Vec<String>,
    /// 실행할 프로그램이나 그 프로그램이 부르는 것을 바꾸는 환경 변수. 줄에 나오면 이름만 보고 읽기라고 하지 않는다.
    swaps: Vec<String>,
    danger: Vec<String>,
}

impl Table {
    /// 표를 읽는다. 모르는 칸·빈 줄·겹친 이름이 하나라도 있으면 표 전체를 쓰지 않는다.
    pub fn parse(text: &str) -> Result<Self, String> {
        let t: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if t.version != 1 {
            return Err(format!("unknown version {}", t.version));
        }
        if t.rules.is_empty() || t.danger.is_empty() || t.shells.is_empty() {
            return Err("empty table".into());
        }
        let mut ids = HashSet::new();
        for r in &t.rules {
            if !ids.insert(r.id.as_str()) {
                return Err(format!("{}: duplicate id", r.id));
            }
            if !t.kinds.contains(&r.kind) {
                return Err(format!("{}: unknown kind", r.id));
            }
            if r.programs.is_empty() == r.fact.is_none() {
                return Err(format!("{}: needs programs or a fact, not both", r.id));
            }
        }
        let phrases = t.danger.iter().chain(t.rules.iter().flat_map(|r| {
            [&r.programs, &r.sub, &r.any, &r.none, &r.sql, &r.except]
                .into_iter()
                .flatten()
        }));
        let phrases = phrases
            .chain(&t.steer)
            .chain(&t.swaps)
            .chain(t.alone.values().chain(t.plain_options.values()).flatten())
            .chain(t.readers.iter().flat_map(|r| {
                [&r.programs, &r.sub, &r.unless, &r.unless_words]
                    .into_iter()
                    .flatten()
            }));
        if phrases.into_iter().any(|p| p.trim().is_empty()) {
            return Err("empty word".into());
        }
        Ok(t)
    }
}

/// 명령이 향하는 저장소.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Repo {
    Private,
    OwnPublic,
    OtherPublic,
    /// 모름 — 공개인 것으로 본다.
    Unknown,
}

/// 명령이 실행될 자리. **부르는 쪽이 스스로 확인한 사실만** 넣는다.
pub struct Scene<'a> {
    pub cwd: Option<&'a str>,
    /// 이 턴이 만든 폴더(절대 경로, 심링크를 푼 것).
    pub made: &'a [String],
    /// 확인된 시험용 대상 — `db:127.0.0.1:5555`·`container:이름`·`kube:컨텍스트`·`volume:이름`·`compose:이름`.
    pub trial: &'a [String],
    /// 표의 `fact` 와 맞출 이름들.
    pub facts: &'a [&'a str],
    /// 저장소(`-R` 의 값, 없으면 `None` = 지금 폴더의 것)의 공개 여부.
    pub repo: &'a dyn Fn(Option<&str>) -> Repo,
    /// 절대 경로의 `..`·심링크를 푼다. 마지막 이름은 끝에 `/` 가 있을 때만 푼다(없으면 링크만 지워진다). 못 풀면 `None`.
    pub resolve: &'a dyn Fn(&str) -> Option<String>,
    /// 이 폴더(심링크를 푼 절대 경로)가 든 git 작업 폴더의 꼭대기. 저장소가 아니거나 모르면 `None`.
    pub root: &'a dyn Fn(&str) -> Option<String>,
}

/// 걸린 줄 하나.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub id: String,
    pub kind: String,
    pub ask: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// 읽었고, 물을 것이 없다 — 읽기만 하는 것으로 알거나, 표의 줄이 대상까지 보고 괜찮다고 한 것뿐이다.
    Clear,
    /// 다 읽지 못했다. 위험한 낱말은 안 보인다.
    Unread,
    /// 묻는다.
    Ask,
}

/// 묻는 까닭.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// 표를 읽지 못했다.
    NoTable,
    /// 표의 줄에 걸렸다.
    Listed,
    /// 물을지 아직 정하지 않은 줄에만 걸렸다.
    Undecided,
    /// 못 읽은 자리에 위험한 낱말이 보인다.
    DangerWord,
    /// 너무 길거나 깊어 끝까지 읽지 않았다.
    TooMuch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verdict {
    pub answer: Answer,
    pub why: Option<Why>,
    /// 걸린 줄(묻지 않는 줄도 싣는다).
    pub hits: Vec<Hit>,
}

/// 명령 한 줄을 판정한다. `table` 이 `None` 이면(못 읽음) 묻는다.
pub fn judge(table: Option<&Table>, line: &str, scene: &Scene) -> Verdict {
    let Some(table) = table else {
        return Verdict {
            answer: Answer::Ask,
            why: Some(Why::NoTable),
            hits: Vec::new(),
        };
    };
    let mut j = Judge::new(table, scene);
    for r in &table.rules {
        if r.fact.as_deref().is_some_and(|f| scene.facts.contains(&f)) {
            j.hit(r);
        }
    }
    let at = At {
        cwds: vec![scene.cwd.map(str::to_owned)],
        remote: false,
        trial: false,
        depth: 0,
        fed: None,
    };
    // 셸에 넘길 수 없는 글자다 — 안에서 쓰는 표지와 섞이지 않게 읽지 않는다.
    j.over |= line.contains('\0');
    j.line(line, &at);
    if j.held && j.again {
        // 글로 적은 치환이 값을 거쳐 실행될 수 있다. 어느 값이 어디로 가는지는 따라가지 않는다.
        j.blind(line);
    }
    j.net(line, &at);
    let asks = |want: Option<bool>| j.hits.iter().any(|h| h.ask == want);
    let why = if asks(Some(true)) {
        Some(Why::Listed)
    } else if asks(None) {
        Some(Why::Undecided)
    } else if j.danger {
        Some(Why::DangerWord)
    } else if j.over {
        Some(Why::TooMuch)
    } else {
        None
    };
    Verdict {
        answer: match why {
            Some(_) => Answer::Ask,
            None if j.unread => Answer::Unread,
            None => Answer::Clear,
        },
        why,
        hits: j.hits,
    }
}

/// 줄이 실행되는 자리.
#[derive(Clone)]
struct At {
    /// 있을 수 있는 지금 폴더들. `None` 은 모름.
    cwds: Vec<Option<String>>,
    remote: bool,
    /// 확인된 시험용 컨테이너·클러스터 안.
    trial: bool,
    depth: usize,
    /// 이 줄 전체가 바깥에서 받는 표준 입력.
    fed: Option<Fed>,
}

/// 묶음이나 줄 전체가 받는 표준 입력. 칸은 [`Input`] 과 같다.
#[derive(Clone)]
struct Fed {
    text: Option<Rc<str>>,
    unseen: bool,
    open: bool,
}

/// 한 명령의 표준 입력.
#[derive(Clone, Copy, Default)]
struct Input<'a> {
    text: Option<&'a str>,
    /// 줄에 없는 내용(파일·앞 명령의 출력).
    unseen: bool,
    /// `text` 에 셸이 채워 넣는 자리가 있다.
    open: bool,
}

impl Input<'_> {
    /// 안쪽 줄에 물려줄 꼴. 받는 것이 없으면 `None`.
    fn fed(self) -> Option<Fed> {
        (self.text.is_some() || self.unseen).then(|| Fed {
            text: self.text.map(Rc::from),
            unseen: self.unseen,
            open: self.open,
        })
    }
}

/// 인자 하나가 놓인 자리.
struct Slot<'a> {
    /// 이 자리에서 다음 낱말을 값으로 받는 옵션들.
    valued: [&'a [String]; 3],
    /// 앞 옵션의 값이다.
    value: bool,
    /// 옵션도 옵션의 값도 아니다.
    named: bool,
}

struct Judge<'a> {
    t: &'a Table,
    s: &'a Scene<'a>,
    hits: Vec<Hit>,
    unread: bool,
    danger: bool,
    /// 지금까지 훑은 양.
    work: usize,
    /// 상한을 넘었다.
    over: bool,
    /// 대상을 바꾸는 환경 변수가 나왔다.
    steered: bool,
    /// 옮기거나 이은 것이 있다 — 만든 폴더 안에 밖의 것이 들어 있을 수 있다.
    brought: bool,
    /// 입력이 누구에게 갔는지 틀리게 읽기 쉬운 줄이 있다([`zsh_only`]).
    odd: bool,
    /// 글로만 적힌 치환이 있다([`Scan::held`]).
    held: bool,
    /// 셸이 값을 다시 읽는 자리가 있다([`Scan::again`]).
    again: bool,
    /// 줄에 적힌 입력 전부.
    inputs: Fed,
    /// 있으면 모든 명령이 이것을 받은 것으로 본다.
    flood: Option<Fed>,
}

/// `printf` 의 틀이 값을 수로 읽는가.
fn counts(format: &str) -> bool {
    format.replace("%%", "").split('%').skip(1).any(|part| {
        let kind = part.trim_start_matches(|c: char| c.is_ascii_digit() || "-+ #.'".contains(c));
        !kind.starts_with(['s', 'b', 'q', 'c'])
    })
}

/// 셸이 스스로 하는 명령이 값을 셈·첨자·이름으로 다시 읽을 수 있게 적혔는가.
fn rereads(prog: &str, args: &[Word]) -> bool {
    let first = args.first();
    match prog {
        "[" | "test" | "[[" => {
            let end = args
                .iter()
                .position(|w| w.is("]") || w.is("]]"))
                .unwrap_or(args.len());
            let args = &args[..end];
            // 조건의 이름이 변수에 들었거나, 값 하나가 여러 낱말이 될 수 있다.
            let hidden = match args {
                [a] => a.open && !a.quoted,
                [a, _] => a.open,
                [_, a, _] => a.open,
                [_, _, _, ..] => args.iter().any(|w| w.open),
                [] => false,
            };
            let many = |w: &Word| {
                ["$@", "$*", "[@]", "[*]"]
                    .iter()
                    .any(|x| w.text.contains(x))
            };
            (prog != "[[" && (hidden || args.iter().any(many)))
                || args.iter().any(|w| NAMES.contains(&w.text.as_str()))
        }
        // 번호를 셈으로 읽는 셸이 있다.
        "exit" | "return" | "shift" | "break" | "continue" => args.iter().any(|w| {
            let digits = w.text.strip_prefix('-').unwrap_or(&w.text);
            !(digits.chars().all(|c| c.is_ascii_digit()) || matches!(digits, "$?" | "$#" | "$$"))
        }),
        "printf" => {
            let format = args.iter().find(|w| w.text != "--");
            first.is_some_and(|w| w.text.starts_with("-v") || w.open && !w.quoted)
                || format.is_some_and(|w| args.len() > 1 && (w.open || counts(&w.text)))
        }
        "wait" => args.iter().enumerate().any(|(i, w)| {
            w.text.starts_with("-") && w.text != "-n" || w.open && i + 1 < args.len()
        }),
        "set" => args
            .iter()
            .any(|w| w.text.contains('A') && w.text.starts_with(['-', '+'])),
        "export" | "local" | "unset" | "readonly" => args.iter().any(|w| {
            let name = w.text.split('=').next().unwrap_or("");
            let name = name.strip_suffix('+').unwrap_or(name);
            let plain = matches!(name, "-x" | "-p" | "-f" | "-g" | "-v" | "-r" | "--")
                || !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            !plain
        }),
        _ => false,
    }
}

/// `set` 이 적힌 글을 다르게 읽게 하는 설정을 켤 수 있는가.
fn sets_unknown(args: &[Word]) -> bool {
    let mut it = args.iter();
    while let Some(w) = it.next() {
        if w.text == "--" || w.text == "-" {
            return false;
        }
        if w.open || w.glob {
            return true;
        }
        let Some(letters) = w.text.strip_prefix(['-', '+']) else {
            return false;
        };
        let Some((_, name)) = letters.split_once('o') else {
            continue;
        };
        let known = |w: &Word| !w.open && !w.glob && PLAIN_SET.contains(&w.text.as_str());
        // `-oe 이름` 은 셸마다 다르게 읽는다.
        if !name.is_empty() || it.next().is_some_and(|w| !known(w)) {
            return true;
        }
    }
    false
}

/// `a|b*|*c` 꼴 맞추기.
fn fits(pattern: &str, text: &str) -> bool {
    pattern.split('|').any(|p| {
        let (head, p) = p.strip_prefix('*').map_or((false, p), |p| (true, p));
        let (tail, p) = p.strip_suffix('*').map_or((false, p), |p| (true, p));
        match (head, tail) {
            (true, true) => text.contains(p),
            (true, false) => text.ends_with(p),
            (false, true) => text.starts_with(p),
            (false, false) => text == p,
        }
    })
}

/// 옵션 하나가 표의 꼴에 맞는가 — 묶은 짧은 옵션(`-rf`)과 줄여 적은 긴 옵션(`--forc`)도 본다.
fn flag_fits(want: &str, arg: &str) -> bool {
    flag_is(want, arg)
        || matches!(want.as_bytes(), [b'-', letter] if *letter != b'-'
            && bundle(arg).is_some_and(|b| b.contains(char::from(*letter))))
}

/// 묶음을 이미 푼 옵션이 표의 꼴에 맞는가.
fn flag_is(want: &str, arg: &str) -> bool {
    if fits(want, arg) {
        return true;
    }
    if let Some(name) = arg.strip_prefix("--") {
        let name = name.split('=').next().unwrap_or("");
        let Some(want) = want.strip_prefix("--") else {
            return false;
        };
        let full = want.trim_end_matches('*');
        return name == full || (name.len() >= 3 && full.starts_with(name));
    }
    let (Some(w), Some(a)) = (want.strip_prefix('-'), arg.strip_prefix('-')) else {
        return false;
    };
    let mut wc = w.chars();
    let (Some(letter), None) = (wc.next(), wc.next()) else {
        return false;
    };
    a.starts_with(letter)
}

/// 짧은 옵션의 묶음(`-rf`)인가.
fn bundle(arg: &str) -> Option<&str> {
    let a = arg.strip_prefix('-')?;
    (!a.is_empty() && a.len() <= 8 && a.chars().all(|c| c.is_ascii_alphabetic())).then_some(a)
}

/// 빼 주는 옵션이 **글자 그대로** 있는가. `args` 는 묶음을 풀기 **전**의 낱말들이다 — 풀어서 나온 글자는 표에 빠진 옵션의 값일 수 있다.
/// `alone` 은 값을 받지 않는 것으로 아는 긴 옵션들이다.
fn plainly(want: &str, args: &[Word], slots: &[Slot], alone: &[String]) -> bool {
    let end = args
        .iter()
        .position(|a| a.text == "--")
        .unwrap_or(args.len());
    (0..end).any(|i| {
        let a = &args[i];
        // 모르는 긴 옵션 바로 뒤는 그 옵션의 값일 수 있다.
        let maybe_value = i.checked_sub(1).is_some_and(|n| {
            let before = args[n].text.as_str();
            !slots[n].value
                && before.starts_with("--")
                && !before.contains('=')
                && !alone.iter().any(|f| fits(f, before))
        });
        !slots[i].value
            && !a.open
            && a.text == want
            && !maybe_value
            && args.get(i + 1).is_none_or(|next| next.text != "false")
    })
}

/// 빼 주는 옵션을 되돌리는 꼴(`--no-x`·`--x=…`, 줄여 적은 것도)이 있는가.
fn undone(none: &[String], args: &[Word]) -> bool {
    none.iter()
        .filter_map(|want| want.strip_prefix("--"))
        .any(|name| {
            let (off, set) = (format!("--no-{name}"), format!("--{name}"));
            args.iter().any(|a| {
                let (head, value) = a
                    .text
                    .split_once('=')
                    .map_or((a.text.as_str(), false), |(h, _)| (h, true));
                (head.len() > "--no-".len() && off.starts_with(head))
                    || (value && head.len() > 2 && set.starts_with(head))
            })
        })
}

/// 낱말 경계로 말을 찾는다(`updated_at` 은 `update` 가 아니다).
fn has_word(text: &str, word: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    // `pg_drop_*` 은 그렇게 시작하는 말이다.
    let (word, more) = word.strip_suffix('*').map_or((word, false), |w| (w, true));
    text.match_indices(word).any(|(i, m)| {
        !text[..i].chars().next_back().is_some_and(part)
            && (more || !text[i + m.len()..].chars().next().is_some_and(part))
    })
}

/// 접속 글(`host=x port = 5`)에 이 칸이 있는가.
fn has_key(text: &str, key: &str) -> bool {
    text.match_indices(key).any(|(i, m)| {
        !text[..i]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_')
            && text[i + m.len()..].trim_start().starts_with('=')
    })
}

fn squeeze(text: &str) -> String {
    let mut s = text
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    s.push(' ');
    s
}

fn base(word: &str) -> String {
    let b = word.rsplit(['/', '\\']).next().unwrap_or("");
    let b = b.to_lowercase();
    b.strip_suffix(".exe").map_or(b.clone(), str::to_owned)
}

fn assignment(w: &Word) -> Option<(&str, &str)> {
    let (name, value) = w.text.split_once('=')?;
    let name = name.strip_suffix('+').unwrap_or(name);
    let ok = !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    ok.then_some((name, value))
}

/// 명령이 아니라 문법인 첫 낱말.
const GRAMMAR: &[&str] = &[
    "for", "case", "select", "in", "fi", "done", "esac", "}", "[", "[[", "test",
];
/// 몸통이 적힌 차례와 다르게(여러 번·나중에) 도는 문법.
const REPEATS: &[&str] = &["for", "while", "until", "select", "repeat", "function"];
/// 뒤에 적힌 이름의 변수를 `=` 없이 바꾸는 명령.
const SETTERS: &[&str] = &["read", "printf", "mapfile", "readarray", "getopts", "for"];
/// 적은 글을 셈으로 읽는 비교.
const COUNTS: &[&str] = &["-eq", "-ne", "-lt", "-le", "-gt", "-ge"];
/// 적은 글을 변수 이름이나 번호로 읽는 조건.
const NAMES: &[&str] = &["-v", "-R", "-t"];
/// 값을 정하면 셸이 셈으로 읽는 변수.
const NUMBERS: &[&str] = &[
    "RANDOM",
    "SRANDOM",
    "SECONDS",
    "OPTIND",
    "LINENO",
    "COLUMNS",
    "LINES",
    "SHLVL",
    "ERRNO",
    "UID",
    "EUID",
    "GID",
    "EGID",
    "PPID",
    "TTYIDLE",
    "FUNCNEST",
    "KEYTIMEOUT",
    "LISTMAX",
    "LOGCHECK",
    "MAILCHECK",
    "PERIOD",
    "TMOUT",
    "BAUD",
    "DIRSTACKSIZE",
    "SAVEHIST",
    "ARGC",
    "HIST*",
    "REPORT*",
    "TRY_BLOCK_*",
    "EPOCH*",
    "BASH*",
    "ZSH_*",
    "ZLE_*",
    "status",
];
/// 뒤의 글을 다시 풀지 않는 것으로 아는 `set -o` 의 이름.
const PLAIN_SET: &[&str] = &[
    "errexit",
    "nounset",
    "pipefail",
    "xtrace",
    "verbose",
    "noglob",
    "noclobber",
    "allexport",
    "errtrace",
    "functrace",
    "monitor",
    "notify",
    "physical",
    "posix",
];
/// 쓰면 사라지거나 화면으로 가는 곳.
const SINKS: &[&str] = &["/dev/null", "/dev/stdout", "/dev/stderr", "/dev/tty"];
/// mysql 클라이언트가 스스로 하는 것 — 셸을 부르거나 파일을 읽고 쓰거나 다른 서버로 옮긴다.
const CLIENT_WORDS: &[&str] = &["system", "source", "tee", "pager", "edit", "connect"];
/// 셸이 읽거나 실행하는 것을 바꾸지 않는 긴 옵션.
const SHELL_OPTIONS: &[&str] = &["--", "--norc", "--noprofile", "--posix", "--login"];
/// 다음 낱말을 값으로 받는 ssh 옵션.
const SSH_TAKES: &[&str] = &[
    "-B", "-b", "-c", "-D", "-E", "-e", "-F", "-I", "-i", "-J", "-L", "-l", "-m", "-O", "-o", "-P",
    "-p", "-Q", "-R", "-S", "-W", "-w",
];
/// 받은 것 말고도 파일에 쓰거나 줄에 없는 설정을 읽는 wget 옵션.
const WGET_FILES: &[&str] = &[
    "-e",
    "--execute",
    "--config",
    "--save-cookies",
    "--warc-*",
    "--rejected-log",
    "--hsts-file",
    "--use-askpass",
];
const MOVERS: &[&str] = &["cd", "pushd", "popd"];
/// 밖의 것을 만든 폴더 안으로 들이는 프로그램.
const BRINGERS: &[&str] = &["mv", "ln", "mount", "bindfs"];
/// 표준 프로그램이 있는 폴더 — 다른 자리의 같은 이름은 그 프로그램이 아니다.
const BINS: &[&str] = &[
    "/bin/",
    "/sbin/",
    "/usr/bin/",
    "/usr/sbin/",
    "/usr/local/bin/",
    "/opt/homebrew/bin/",
    "/Applications/Harkroom.app/Contents/MacOS/",
];
const OPENERS: &[&str] = &["if", "for", "while", "until", "case", "select", "{"];
const CLOSERS: &[&str] = &["fi", "done", "esac", "}"];
/// 같은 조각의 뒤쪽에 오는 `{` 도 묶음을 여는 예약어(`coproc 이름 {`·zsh 의 `if [[ x ]] {`·`} always {`).
const BRACED: &[&str] = &[
    "function", "coproc", "always", "if", "elif", "while", "until", "for", "select", "repeat",
];

/// 앞붙은 예약어·환경 변수를 뗀다.
fn body(words: &[Word]) -> &[Word] {
    let mut rest = words;
    while let Some((w, after)) = rest.split_first() {
        rest = if w.text == "function" {
            after.get(1..).unwrap_or_default()
        } else if w.text == "time" {
            let n = after.iter().take_while(|w| w.text == "-p").count();
            if after.get(n).is_some_and(|w| w.text.starts_with('-')) {
                // 예약어가 받지 않는 옵션이다 — 셸에 따라 `/usr/bin/time` 이 뒤의 명령을 실행한다.
                break;
            }
            &after[n..]
        } else if LEAD.contains(&w.text.as_str()) || assignment(w).is_some() {
            after
        } else {
            break;
        };
    }
    rest
}

/// 문법인 낱말들과 같은 조각에 이어 적은 명령(`} always { 명령`·zsh 의 `if [[ x ]] { 명령`). 없으면 `None`.
fn tail<'w>(words: &[Word], argv: &'w [Word]) -> Option<&'w [Word]> {
    let (first, after) = argv.split_first()?;
    if first.quoted {
        return None;
    }
    let past = |end: &str| {
        let n = after.iter().position(|w| w.is(end))?;
        after.get(n + 1..)
    };
    let rest = match first.text.as_str() {
        "}" | "fi" | "done" | "esac" => {
            let always = after.first().is_some_and(|w| w.is("always"));
            &after[usize::from(always)..]
        }
        "[[" => past("]]")?,
        "[" => past("]")?,
        "for" | "select" | "test" => past("{")?,
        "repeat" => after.get(1..)?,
        _ if after.first().is_some_and(|w| w.is("{")) && words.iter().any(|w| w.is("coproc")) => {
            &after[1..]
        }
        _ => return None,
    };
    (!rest.is_empty()).then_some(rest)
}

fn joined(words: &[Word]) -> String {
    words
        .iter()
        .map(|w| w.text.as_str())
        .collect::<Vec<_>>()
        .join(" ")
}

/// 주소에서 `(호스트, 포트)`. 못 읽으면 `None`.
fn host_of(url: &str) -> Option<(String, Option<String>)> {
    let rest = match url.split_once("://") {
        Some((scheme, r)) if scheme.chars().all(|c| c.is_ascii_alphanumeric()) => r,
        _ => url,
    };
    let auth = rest.split(['/', '?', '#']).next()?;
    let auth = auth.rsplit('@').next()?;
    if let Some(v6) = auth.strip_prefix('[') {
        let (h, tail) = v6.split_once(']')?;
        return Some((h.to_owned(), tail.strip_prefix(':').map(str::to_owned)));
    }
    let (h, p) = match auth.split_once(':') {
        Some((h, p)) => (h, Some(p.to_owned())),
        None => (auth, None),
    };
    (!h.is_empty()).then(|| (h.to_lowercase(), p))
}

/// curl·wget 이 http(s) 로 읽는 주소인가. `gopher:/x` 처럼 빗금 하나만 적어도 다른 프로토콜로 읽는다.
fn is_web(url: &str) -> bool {
    let url = url.to_lowercase();
    match url.split_once(":/") {
        Some((scheme, _)) if !scheme.contains(['/', '?', '#']) => {
            matches!(scheme, "http" | "https")
        }
        // 프로토콜을 안 적으면 curl 은 호스트의 앞말로 짐작한다.
        _ => !["ftp.", "dict.", "ldap.", "imap.", "smtp.", "pop3."]
            .iter()
            .any(|p| url.rsplit('@').next().is_some_and(|h| h.starts_with(p))),
    }
}

/// 값을 받는 옵션과 그 값들. `takes` 는 값을 받는 옵션의 이름이고, 옵션이 아닌 낱말이 `names` 개를 넘으면 그만 읽는다.
fn options<'n>(args: &[Word], takes: &[&'n str], names: usize) -> Vec<(&'n str, Word)> {
    let mut out = Vec::new();
    let mut seen = 0;
    let mut it = args.iter();
    while let Some(w) = it.next() {
        let part = |text: &str| Word {
            text: text.to_owned(),
            ..w.clone()
        };
        if w.text == "--" {
            break;
        }
        let Some(letters) = w.text.strip_prefix('-').filter(|l| !l.is_empty()) else {
            seen += 1;
            if seen > names {
                break;
            }
            continue;
        };
        let found = if letters.starts_with('-') {
            let (name, value) = match w.text.split_once('=') {
                Some((n, v)) => (n, Some(part(v))),
                None => (w.text.as_str(), None),
            };
            takes
                .iter()
                .find(|t| name.len() > 2 && t.starts_with(name))
                .map(|t| (*t, value))
        } else {
            letters.char_indices().find_map(|(i, c)| {
                let t = takes
                    .iter()
                    .find(|t| t.strip_prefix('-').is_some_and(|t| t.chars().eq([c])))?;
                let rest = &letters[i + c.len_utf8()..];
                Some((*t, (!rest.is_empty()).then(|| part(rest))))
            })
        };
        if let Some((name, value)) = found
            && let Some(value) = value.or_else(|| it.next().cloned())
        {
            out.push((name, value));
        }
    }
    out
}

/// `env -S '글'` 이 실행할 줄 — 글을 그 자리에 풀어 넣는다. `-S` 가 없으면 `None`.
fn split_string(args: &[Word]) -> Option<String> {
    let mut i = 0;
    let (lead, text, next) = loop {
        let w = args.get(i)?;
        let letters = w.text.strip_prefix('-')?;
        if letters.starts_with('-') {
            let (name, value) = match w.text.split_once('=') {
                Some((n, v)) => (n, Some(v)),
                None => (w.text.as_str(), None),
            };
            if name.len() > 2 && "--split-string".starts_with(name) {
                break match value {
                    Some(v) => ("", (v, w.open), i + 1),
                    None => (
                        "",
                        args.get(i + 1).map(|w| (w.text.as_str(), w.open))?,
                        i + 2,
                    ),
                };
            }
            i += 1 + usize::from(
                value.is_none() && ["--unset", "--chdir", "--argv0"].contains(&name),
            );
            continue;
        }
        let Some(n) = letters.find(['S', 'u', 'C', 'P', 'a']) else {
            i += 1;
            continue;
        };
        let rest = &letters[n + 1..];
        if letters[n..].starts_with('S') {
            break if rest.is_empty() {
                (
                    &letters[..n],
                    args.get(i + 1).map(|w| (w.text.as_str(), w.open))?,
                    i + 2,
                )
            } else {
                (&letters[..n], (rest, w.open), i + 1)
            };
        }
        i += 1 + usize::from(rest.is_empty());
    };
    let quoted = |w: &Word| {
        // 모르는 낱말은 옮겨 적은 뒤에도 모르는 낱말이다.
        let mark = if w.open || w.glob { LATER } else { "" };
        format!("'{}{mark}'", w.text.replace('\'', "'\\''"))
    };
    let mut said = env_words(text.0);
    if text.1 {
        // 셸이 채워 넣는 자리가 있다 — 어디인지 보이지 않을 수 있으니 끝에도 모르는 글을 단다.
        for w in &mut said {
            w.open |= w.text.contains('$');
        }
        match said.last_mut() {
            Some(w) => w.open = true,
            None => said.push(word(LATER.into())),
        }
    }
    let mut out = vec!["env".to_owned()];
    out.extend(args[..i].iter().map(quoted));
    if !lead.is_empty() {
        out.push(format!("-{lead}"));
    }
    out.extend(said.iter().map(quoted));
    out.extend(args.get(next..).unwrap_or_default().iter().map(quoted));
    Some(out.join(" "))
}

/// `env -S` 의 글을 `env` 가 나누는 대로 나눈다. 셸과 달리 `;`·`|`·`>` 는 글자이고, 낱말 맨 앞의 `#` 부터 **그 글의 끝까지**가
/// 주석이다 — 글 뒤에 따로 적은 인자는 주석이 아니다.
fn env_words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    let mut cur: Option<Word> = None;
    let mut quote: Option<char> = None;
    let mut it = text.chars().peekable();
    while let Some(x) = it.next() {
        let bare = quote.is_none();
        match x {
            '\'' | '"' if bare => {
                quote = Some(x);
                cur.get_or_insert_default();
            }
            _ if quote == Some(x) => quote = None,
            ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}' if bare => out.extend(cur.take()),
            '#' if bare && cur.is_none() => break,
            '\\' => {
                let Some(n) = it.next() else { break };
                if quote == Some('\'') {
                    let w = cur.get_or_insert_default();
                    if !matches!(n, '\\' | '\'') {
                        w.text.push('\\');
                    }
                    w.text.push(n);
                    continue;
                }
                let n = match n {
                    'c' if bare => break,
                    '_' if bare => {
                        out.extend(cur.take());
                        continue;
                    }
                    '_' => ' ',
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    'v' => '\u{b}',
                    'f' => '\u{c}',
                    n => n,
                };
                cur.get_or_insert_default().text.push(n);
            }
            _ => {
                let w = cur.get_or_insert_default();
                // `${이름}` 은 `env` 가 바꿔 넣는다.
                w.open |= x == '$' && quote != Some('\'') && it.peek() == Some(&'{');
                w.text.push(x);
            }
        }
    }
    out.extend(cur);
    out
}

/// 앞 명령의 출력과 줄에 적은 입력이 함께 있을 때 — 셸에 따라 뒤의 것만 읽거나 둘 다 읽는다.
fn both(front: Option<Fed>, own: Option<Fed>, work: &mut usize) -> Option<Fed> {
    let (front, own) = match (front, own) {
        (Some(front), Some(own)) => (front, own),
        (front, own) => return own.or(front),
    };
    Some(Fed {
        text: match (front.text, own.text) {
            (Some(a), Some(b)) => {
                *work += a.len() + b.len();
                if *work > MAX_WORK {
                    // 부르는 쪽이 그만 읽고 묻는다.
                    return Some(Fed {
                        text: Some(b),
                        ..own
                    });
                }
                Some(format!("{a}\n{b}").into())
            }
            (a, b) => b.or(a),
        },
        unseen: true,
        open: front.open || own.open,
    })
}

/// `front` 의 글이 `fed` 에 이미 들어 있는가.
fn holds(fed: Option<&Fed>, front: Option<&Fed>) -> bool {
    let text = |f: Option<&Fed>| f.and_then(|f| f.text.clone());
    fed.is_some()
        && text(front).is_none_or(|front| text(fed).is_some_and(|fed| fed.starts_with(&*front)))
}

/// 조각에 바로 적은 표준 입력.
fn written(p: &Piece) -> Option<Fed> {
    (p.stdin.is_some() || p.stdin_file).then(|| Fed {
        text: p.stdin.as_deref().map(Rc::from),
        unseen: true,
        open: p.stdin_open,
    })
}

/// 표준 입력을 묶음을 여는 말보다 앞에 적었는가 — 그러면 그 입력은 명령이 아니라 묶음의 것이다.
fn before_group(p: &Piece) -> bool {
    let after = p.stdin_at.and_then(|n| p.words.get(n..));
    after.is_some_and(|words| words.iter().any(|w| OPENERS.iter().any(|o| w.is(o))))
}

/// `i` 번째 조각이 `)` 바로 뒤에 이어지는가. `( x ) || y` 는 아니다.
fn after_paren(s: &Scan, i: usize) -> bool {
    let p = &s.pieces[i];
    p.closed && p.depth == p.floor && i > 0 && s.pieces[i - 1].depth > p.floor
}

/// 표준 입력을 앞에서 끝난 것(`)`·`}`·`]]`)에 바로 이어 적었는가 — 그러면 뒤의 명령이 아니라 그것의 입력이다. zsh 는 그 뒤에 명령을
/// 이어 적을 수 있다.
fn after_end(s: &Scan, i: usize) -> bool {
    let p = &s.pieces[i];
    let Some(at) = p.stdin_at else { return false };
    let ended = match at.checked_sub(1).and_then(|n| p.words.get(n)) {
        Some(w) => w.is("]]") || CLOSERS.iter().any(|c| w.is(c)),
        None => after_paren(s, i),
    };
    ended && at < p.words.len()
}

/// 명령 없이 앞붙은 예약어뿐인가(`time`·`!`·이름 없는 `function`). 낱말이 없어도 그렇다.
fn leads_only(words: &[Word]) -> bool {
    words
        .iter()
        .all(|w| !w.quoted && (w.text == "-p" || LEAD.contains(&w.text.as_str())))
}

/// 묶음을 열어, 바로 뒤에 적은 입력이 그 안의 명령의 것이 되는 말인가. `]]` 바로 뒤의 입력은 조건의 것이라 아니다.
fn opens(w: &Word) -> bool {
    ["{", "always"].iter().any(|o| w.is(o))
}

/// zsh 에서만 되는 짧은 꼴이나 이름 없는 함수가 있는가 — 묶음이 어디서 끝나는지, 입력이 누구의 것인지 틀리게 읽기 쉽다.
/// bash 에서도 되는 꼴은 되도록 빼지만, 틀리게 더 찾아도 [`Judge::net`] 이 한 번 더 볼 뿐이다.
fn zsh_only(s: &Scan) -> bool {
    // `do`·`then` 없이 끝나는 반복문·조건문의 수.
    let (mut loops, mut tests) = (0usize, 0usize);
    for p in &s.pieces {
        if p.unnamed
            || (p.closed && p.words.first().is_some_and(|w| !follows_end(w)))
            || before_group(p)
        {
            return true;
        }
        let mut free = true;
        for (i, w) in p.words.iter().enumerate() {
            let next = p.words.get(i + 1);
            let text = if w.quoted { "" } else { w.text.as_str() };
            let follows = match text {
                // `;` 없이 닫거나, 닫는 말 바로 뒤에 명령을 잇는다.
                "}" => {
                    i > 0 && !CLOSERS.iter().any(|c| p.words[i - 1].is(c))
                        || next.is_some_and(|w| !follows_end(w))
                }
                "fi" | "done" | "esac" if free => next.is_some_and(|w| !follows_end(w)),
                "]]" => next.is_some(),
                "always" | "repeat" | "foreach" => free,
                "function" if free => next.is_none_or(|w| w.is("{")),
                _ => false,
            };
            if follows {
                return true;
            }
            if free {
                match text {
                    "for" | "while" | "until" | "select" => loops += 1,
                    "if" | "elif" => tests += 1,
                    "do" => loops = loops.saturating_sub(1),
                    "then" => tests = tests.saturating_sub(1),
                    _ => {}
                }
            }
            free = free && (LEAD.contains(&text) || CLOSERS.contains(&text) || text == "-p");
        }
    }
    loops + tests > 0
}

/// bash 에서도 `}`·`fi` 뒤에 `;` 없이 올 수 있는 말인가.
fn follows_end(w: &Word) -> bool {
    CLOSERS.iter().any(|c| w.is(c)) || ["then", "else", "elif", "do"].iter().any(|o| w.is(o))
}

/// `i` 번째 조각이 괄호로 이어진, 명령 없는 앞 조각. 괄호 앞의 예약어나 `<`·`>` 는 따로 조각이 된다.
fn leader(s: &Scan, i: usize) -> Option<usize> {
    let n = i.checked_sub(1).filter(|_| s.pieces[i].glued)?;
    let before = &s.pieces[n];
    // 앞에서 열린 묶음(`} always {`·`while [[ x ]] {`)은 뒤에 적은 것과 상관없다.
    let opened = before.words.iter().rposition(opens);
    let words = &before.words[opened.map_or(0, |n| n + 1)..];
    let words = match words.split_last() {
        Some((w, rest)) if w.is("function") => rest,
        _ => words,
    };
    (before.depth == s.pieces[i].floor && leads_only(words)).then_some(n)
}

/// 조각마다 받는 표준 입력 — 앞 명령의 출력(`piped`)이거나, 그 조각이 든 묶음(괄호·`{ }`·반복문·조건문)이 통째로 받는 것이다.
/// 안쪽 묶음의 것이 먼저다. 이어 붙인 글의 양을 `work` 에 더하고, 상한을 넘으면 `None`.
fn group_inputs(s: &Scan, piped: &[Option<Fed>], work: &mut usize) -> Option<Vec<Option<Fed>>> {
    /// `{ }` 로 묶지 않은, 이름 없는 함수의 몸통. 닫는 말이 없다.
    const UNNAMED: &str = "()";
    struct Open {
        /// 괄호면 그 안쪽 깊이.
        paren: Option<usize>,
        /// 괄호가 아니면 닫는 말.
        end: &'static str,
        start: usize,
        fed: Option<Fed>,
        /// zsh 의 `if [[ x ]] { … }` 처럼 이 `}` 로 바깥의 `if`·반복문까지 끝난다.
        short: bool,
        /// 닫는 말이 꼭 있다(`then`·`do` 가 나왔거나 `{`·`case`·괄호다). 아니면 zsh 의 짧은 꼴이라 닫는 말 없이 끝났을 수 있다.
        full: bool,
    }
    /// 받은 입력과, 그 자리가 정말 그 묶음 안인지 모르는가.
    type Slot = (Option<Fed>, bool);
    /// `fed` 를 조각들에 준다. 안쪽 묶음에서 이미 받은 조각은 그대로 두되, 그 묶음이 어디서 끝났는지 모르면 둘 다 받은 것으로 본다.
    fn give(fed: &Fed, loose: bool, slots: &mut [Slot], work: &mut usize) {
        // 같은 글을 받은 이웃은 이어 붙인 글도 나눠 쓴다.
        let mut last: Option<(Option<Rc<str>>, Fed)> = None;
        for (slot, soft) in slots {
            match slot {
                None => {
                    *slot = Some(fed.clone());
                    *soft = loose;
                }
                Some(had) if *soft => {
                    let same = |a: &Option<Rc<str>>, b: &Option<Rc<str>>| match (a, b) {
                        (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                        (a, b) => a.is_none() && b.is_none(),
                    };
                    let known = last.take().filter(|(text, _)| same(text, &had.text));
                    let text = had.text.clone();
                    let all = match known {
                        Some((_, mut all)) => {
                            all.open |= had.open;
                            all
                        }
                        None => match both(Some(fed.clone()), Some(had.clone()), work) {
                            Some(all) => all,
                            None => return,
                        },
                    };
                    *had = all.clone();
                    *soft = loose;
                    last = Some((text, all));
                    if *work > MAX_WORK {
                        return;
                    }
                }
                Some(_) => {}
            }
        }
    }
    fn close(
        open: Open,
        end: usize,
        own: Option<Fed>,
        loose: bool,
        out: &mut [Slot],
        work: &mut usize,
    ) {
        if let Some(fed) = both(open.fed, own, work) {
            give(&fed, loose, &mut out[open.start..end], work);
        }
    }
    let mut out: Vec<Slot> = vec![(None, false); s.pieces.len()];
    let mut stack: Vec<Open> = Vec::new();
    // 앞 명령의 출력을 명령이 아니라 묶음이 받은 조각들.
    let mut taken = Vec::new();
    // zsh 의 `} always` 뒤 — 다음 `{` 는 앞 묶음에 이어진다.
    let mut again = false;
    // 조각마다, 그 조각의 묶음이 가져가지 않고 남은 입력.
    let mut left: Vec<Option<Fed>> = Vec::with_capacity(s.pieces.len());
    // `[[` 가 열린 채인가 — 안의 `&&`·`||` 에서도 조각이 나뉜다.
    let mut testing = false;
    for (i, p) in s.pieces.iter().enumerate() {
        if *work > MAX_WORK {
            return None;
        }
        // 글은 한 번만 옮겨 담고 나눠 쓴다.
        let own = written(p);
        if matches!(p.join, Join::Then | Join::Behind)
            && let Some(open) = stack.pop_if(|o| o.end == UNNAMED && p.depth == p.floor)
        {
            close(open, i, None, false, &mut out, work);
        }
        while let Some(n) = stack
            .iter()
            .rposition(|o| o.paren.is_some_and(|d| d > p.floor))
        {
            for open in stack.drain(n..).rev() {
                let last = open.paren == Some(p.floor + 1)
                    && (p.words.is_empty() || (p.stdin_at == Some(0) && after_end(s, i)));
                let own = own.clone().filter(|_| last);
                let loose = !open.full && own.is_none();
                close(open, i, own, loose, &mut out, work);
            }
        }
        let closers = p
            .words
            .iter()
            .take_while(|w| !w.quoted && CLOSERS.contains(&w.text.as_str()))
            .count();
        // `} else {` 의 뒤 묶음도 `short` 다.
        let mut chain = false;
        let always = p.words.get(closers).is_some_and(|w| w.is("always"));
        for (at, w) in p.words[..closers].iter().enumerate() {
            // 짝을 찾는다. 그 사이에 남은 것은 zsh 에서 닫는 말 없이 끝난 것이다.
            let inside = stack
                .iter()
                .rev()
                .take(MAX_NEST)
                .take_while(|o| o.paren.is_none());
            // `then`·`do` 없이 끝난 짧은 꼴은 닫는 말의 짝이 아니다.
            let mut same = inside.enumerate().filter(|(_, o)| o.end == w.text);
            let first = same.clone().next();
            if let Some((n, _)) = same.find(|(_, o)| o.full).or(first) {
                let mut n = stack.len() - 1 - n;
                if let Some(own) = own.as_ref().filter(|_| at + 1 == closers) {
                    // `then` 이 바깥 것인데 안쪽 짧은 꼴의 것으로 읽었을 수 있다.
                    let outer = stack[..n]
                        .iter()
                        .rev()
                        .take(MAX_NEST)
                        .take_while(|o| o.paren.is_none() && o.end == w.text && !o.full)
                        .last();
                    if let Some(outer) = outer {
                        give(own, true, &mut out[outer.start..i], work);
                    }
                }
                if always && at + 1 == closers && w.is("}") {
                    // 뒤의 묶음도 앞 묶음과 같은 입력을 받는다.
                    again = true;
                    n += 1;
                } else if stack[n].short {
                    // `else` 는 같은 조각에 이어 적어야 한다.
                    let next = p.words.get(at + 1);
                    chain = next.is_some_and(|w| w.is("else"));
                    let more = chain || next.is_some_and(|w| w.is("elif"));
                    n -= usize::from(!more && n > 0 && matches!(stack[n - 1].end, "fi" | "done"));
                }
                let within = n > 0 && stack[n - 1].paren.is_none() && !stack[n - 1].full;
                for (k, open) in stack
                    .drain(n..)
                    .enumerate()
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                {
                    let own = own.clone().filter(|_| k == 0 && !again);
                    // 바깥이 짧은 꼴이면 닫는 말에 적은 입력은 바깥 것과 함께 읽힌다.
                    let loose = own.is_none() && !open.full || k > 0 || within;
                    close(open, i, own, loose, &mut out, work);
                }
            }
        }
        let mut fed = piped[i].clone();
        // 앞 조각의 입력이 `)` 의 것이라 여기로 오지 않을 수 있다.
        let mut sure = true;
        if let Some(n) = leader(s, i) {
            sure = !(after_paren(s, n) && s.pieces[n].stdin_at == Some(0));
            // 앞 조각이 받고 남긴 것은 뒤의 묶음이나 명령이 받는다.
            fed = both(fed, left[n].clone(), work);
        }
        let keyword = |n: usize| s.pieces[n].words.last().is_some_and(|w| w.is("function"));
        if p.unnamed
            && fed.is_some()
            && !p.words.first().is_some_and(|w| w.is("{"))
            && leader(s, i).is_some_and(keyword)
        {
            // zsh 의 `function () 명령 || 명령` 은 `;`·`&` 앞까지가 몸통이고, 모두 같은 입력을 받는다.
            stack.push(Open {
                paren: None,
                end: UNNAMED,
                start: i,
                fed: fed.clone(),
                short: false,
                full: true,
            });
        }
        for depth in p.floor + 1..=p.depth {
            stack.push(Open {
                paren: Some(depth),
                end: "",
                start: i,
                fed: fed.take(),
                short: false,
                full: sure,
            });
        }
        // 명령 자리인가, 그리고 앞의 예약어가 뒤의 `{` 를 기다리는가.
        let (mut free, mut braced, mut owner) = (true, false, "");
        let (mut before, mut tested) = ("", false);
        testing &= matches!(p.join, Join::And | Join::Other);
        let mut unused = own;
        for (at, w) in p.words.iter().enumerate().skip(closers) {
            let text = if w.quoted { "" } else { w.text.as_str() };
            let first = free || tested;
            let end = match text {
                "{" if first || braced => "}",
                "if" if first => "fi",
                "for" | "while" | "until" | "select" | "repeat" if first => "done",
                "case" if first => "esac",
                _ => "",
            };
            let begins = match text {
                "then" if free => "fi",
                "do" if free => "done",
                _ => "",
            };
            if !begins.is_empty() {
                let inside = stack.iter_mut().rev().take(MAX_NEST);
                let mut inside = inside.take_while(|o| o.paren.is_none());
                if let Some(open) = inside.find(|o| o.end == begins) {
                    open.full = true;
                }
            }
            if end == "}" && again {
                again = false;
            } else if !end.is_empty() {
                // zsh 는 묶음을 여는 말 앞에 입력을 적을 수 있다.
                let early = p.stdin_at.is_some_and(|n| n <= at);
                // `if ( x ) { … }`·`if { x } { … }` 의 뒤 묶음.
                let next = at == closers
                    && (at > 0 && p.words[at - 1].is("}") || at == 0 && after_paren(s, i))
                    && stack
                        .last()
                        .is_some_and(|o| !o.full && matches!(o.end, "fi" | "done"));
                stack.push(Open {
                    paren: None,
                    end,
                    start: i,
                    fed: both(fed.take(), unused.take_if(|_| early), work),
                    short: end == "}"
                        && (chain
                            || next
                            || (!free && !matches!(owner, "function" | "coproc" | "always"))),
                    full: matches!(end, "}" | "esac"),
                });
            }
            if first && BRACED.contains(&text) {
                owner = text;
            }
            braced = (braced && end != "}") || (first && BRACED.contains(&text));
            free = end == "}"
                || (first
                    && (LEAD.contains(&text) || (text == "-p" && matches!(before, "time" | "-p"))));
            // zsh 의 짧은 꼴은 조건 바로 뒤에 다른 묶음을 적을 수 있다.
            testing |= first && text == "[[";
            tested = (text == "]]" && std::mem::take(&mut testing)) || before == "repeat";
            before = text;
        }
        left.push(both(fed.clone(), unused, work));
        if piped[i].is_none() {
            out[i] = (fed, false);
        } else if fed.is_none() {
            taken.push(i);
        }
    }
    while let Some(open) = stack.pop() {
        let loose = !open.full;
        close(open, s.pieces.len(), None, loose, &mut out, work);
    }
    for (i, front) in piped.iter().enumerate().filter(|(_, f)| f.is_some()) {
        if taken.binary_search(&i).is_err() {
            out[i].0.clone_from(front);
        } else if !holds(out[i].0.as_ref(), front.as_ref()) {
            out[i].0 = both(front.clone(), out[i].0.take(), work);
        }
        if let Some(n) = i.checked_sub(1).filter(|n| after_end(s, *n)) {
            // 앞 명령에 적은 입력이 그 앞의 것에 간 것이면, 앞 명령은 묶음의 입력을 읽어 넘긴다.
            let front = out[n].0.clone();
            if !holds(out[i].0.as_ref(), front.as_ref()) {
                out[i].0 = both(front, out[i].0.take(), work);
            }
        }
        if *work > MAX_WORK {
            return None;
        }
    }
    Some(out.into_iter().map(|(fed, _)| fed).collect())
}

/// `$이름`·`${이름}` 을 아는 값으로 바꾼다. 하나라도 모르면 `None`. 붙인 만큼 `work` 에 더하고 상한을 넘으면 그만둔다.
fn expand(text: &str, vars: &BTreeMap<String, String>, work: &mut usize) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let (name, after) = if let Some(r) = rest.strip_prefix('{') {
            r.split_once('}')?
        } else {
            let n = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(rest.len());
            rest.split_at(n)
        };
        let value = vars.get(name)?;
        *work = work.saturating_add(value.len() + 1);
        if *work > MAX_WORK {
            return None;
        }
        out.push_str(value);
        rest = after;
    }
    out.push_str(rest);
    Some(out)
}

/// 낱말이 가리킬 수 있는 변수 이름.
fn var_name(text: &str) -> &str {
    let t = text.strip_prefix("-v").unwrap_or(text);
    let t = t.split(['=', '[']).next().unwrap_or("");
    t.strip_suffix('+').unwrap_or(t)
}

/// 줄에서 딱 한 번, 언제나 실행되는 자리에서 정한 변수만 모은다: (정한 조각의 차례, 이름, 값).
fn fixed_vars(line: &str, s: &Scan) -> Vec<(usize, String, String)> {
    let mut out = Vec::new();
    let mut block = 0i32;
    // 다른 파일·글이 변수를 바꿀 수 있거나 낱말 나누기를 바꾸는 줄.
    if s.pieces.iter().any(|p| {
        body(&p.words)
            .first()
            .is_some_and(|w| matches!(w.text.as_str(), "." | "declare" | "typeset" | "local"))
            || p.words
                .iter()
                .any(|w| w.text.starts_with("IFS=") || matches!(w.text.as_str(), "source" | "eval"))
    }) || line.contains("((")
        || line.contains(":=")
    {
        return out;
    }
    // 이름이 나온 횟수 — `D=`·`D+=`·`"D"=`·`-vD`·`read D` 를 모두 센다.
    let mut named: BTreeMap<&str, usize> = BTreeMap::new();
    for w in s.pieces.iter().flat_map(|p| &p.words) {
        *named.entry(var_name(&w.text)).or_default() += 1;
    }
    for (i, p) in s.pieces.iter().enumerate() {
        if let [w] = p.words.as_slice()
            && block == 0
            && p.depth == 0
            && p.join == Join::Then
            && s.pieces
                .get(i + 1)
                .is_none_or(|n| matches!(n.join, Join::Then | Join::And) && n.depth == 0)
            && let Some((name, value)) = assignment(w)
            && w.text.as_bytes().get(name.len()) == Some(&b'=')
            && named.get(name) == Some(&1)
        {
            let fresh = value
                .strip_prefix("$(mktemp ")
                .and_then(|v| v.strip_suffix(')'))
                .is_some_and(|v| {
                    v.split(' ').any(|a| a == "-d")
                        && !v.contains(|c: char| ";&|<>`$()\n".contains(c))
                });
            if fresh {
                out.push((i, name.to_owned(), FRESH.to_owned()));
            } else if !w.open
                && !w.glob
                && !value.is_empty()
                && !value.contains(|c: char| c.is_whitespace() || "$`~*?[{\u{0}".contains(c))
            {
                out.push((i, name.to_owned(), value.to_owned()));
            }
        }
        for w in &p.words {
            block += i32::from(OPENERS.contains(&w.text.as_str()));
            block -= i32::from(CLOSERS.contains(&w.text.as_str()));
        }
    }
    out
}

impl<'t> Judge<'t> {
    fn new(t: &'t Table, s: &'t Scene<'t>) -> Self {
        Self {
            t,
            s,
            hits: Vec::new(),
            unread: false,
            danger: false,
            work: 0,
            over: false,
            steered: false,
            brought: false,
            odd: false,
            held: false,
            again: false,
            inputs: Fed {
                text: None,
                unseen: false,
                open: false,
            },
            flood: None,
        }
    }

    /// 마지막 그물 — 입력이 누구에게 갔는지 틀리게 읽기 쉬운 줄은, 적힌 입력을 모든 명령이 받았다고 쳐도 물을 것이 없어야
    /// 읽은 것이다. 아니면 못 읽은 것으로 둔다.
    fn net(&mut self, line: &str, at: &At) {
        let given = self.inputs.text.is_some() || self.inputs.unseen;
        let asked = self.hits.iter().any(|h| h.ask != Some(false));
        if !self.odd || !given || asked || self.unread || self.danger || self.over {
            return;
        }
        let mut all = Judge::new(self.t, self.s);
        all.flood = Some(self.inputs.clone());
        all.line(line, at);
        self.unread =
            all.unread || all.danger || all.over || all.hits.iter().any(|h| h.ask != Some(false));
    }

    /// 줄에 적힌 입력을 모은다.
    fn gather(&mut self, s: &Scan) {
        self.odd |= zsh_only(s);
        let mut text = self.inputs.text.take().map(|t| t.to_string());
        for (i, p) in s.pieces.iter().enumerate() {
            let sends = s.pieces.get(i + 1).is_some_and(|p| p.join == Join::Pipe);
            let said = printed(p).filter(|_| sends);
            self.inputs.unseen |= p.stdin_file || (sends && said.is_none());
            self.inputs.open |= p.stdin_open || said.as_ref().is_some_and(|(_, open)| *open);
            for part in p.stdin.iter().chain(said.as_ref().map(|(text, _)| text)) {
                let all = text.get_or_insert_default();
                if !all.is_empty() {
                    all.push('\n');
                }
                all.push_str(part);
            }
        }
        self.inputs.text = text.map(Rc::from);
    }

    fn hit(&mut self, r: &Rule) {
        if !self.hits.iter().any(|h| h.id == r.id) {
            self.hits.push(Hit {
                id: r.id.clone(),
                kind: r.kind.clone(),
                ask: r.ask,
            });
        }
    }

    /// 읽지 못한 글 — 위험한 낱말이 보이는지만 본다.
    fn blind(&mut self, text: &str) {
        self.unread = true;
        self.alarm(text);
    }

    fn alarm(&mut self, text: &str) {
        let text = squeeze(text);
        self.danger |= self.t.danger.iter().any(|d| text.contains(d.as_str()));
    }

    /// 훑을 양을 더한다. 상한을 넘었으면 거짓 — 부른 쪽은 그만 읽는다.
    fn spend(&mut self, n: usize) -> bool {
        self.work = self.work.saturating_add(n);
        self.over |= self.work > MAX_WORK;
        !self.over
    }

    /// 아는 변수를 채운 낱말.
    fn filled(&mut self, w: &Word, vars: &BTreeMap<String, String>) -> Word {
        if !w.open || vars.is_empty() || self.over {
            return w.clone();
        }
        let text = expand(&w.text, vars, &mut self.work);
        self.spend(0);
        match text {
            Some(text) if text != w.text => Word {
                open: text.contains(['`', '~']) || text.contains(LATER),
                text,
                ..w.clone()
            },
            _ => w.clone(),
        }
    }

    /// 파일에 쓴다. 이 턴이 만든 폴더 안이 아니면 읽기만 하는 줄이 아니다.
    fn write(&mut self, to: &Word, at: &At) {
        if !self.spend(to.text.len() + WORD_COST) || (to.text.is_empty() && !to.open) {
            return;
        }
        if !to.open && SINKS.contains(&to.text.as_str()) {
            return;
        }
        self.rules(">", std::slice::from_ref(to), Input::default(), at);
        // 끝에 `/` 를 붙여야 마지막 이름의 링크까지 푼다 — 쓰기는 링크를 따라간다.
        let real = Word {
            text: format!("{}/", to.text),
            ..to.clone()
        };
        let ours = !self.steered && at.trial
            || !at.remote
                && !self.brought
                && !to.glob
                && at.cwds.iter().all(|c| self.made(&real, c.as_deref()));
        self.unread |= !ours;
    }

    fn line(&mut self, line: &str, at: &At) {
        if line.len() > MAX_LINE || at.depth > MAX_DEPTH {
            self.over = true;
        }
        if !self.spend(line.len()) {
            return;
        }
        let s = scan(line);
        if s.broken {
            self.blind(line);
        }
        if self.flood.is_none() {
            self.gather(&s);
        }
        let words = || s.pieces.iter().flat_map(|p| &p.words);
        self.held |= s.held;
        self.again |= s.again
            || words().any(|w| {
                let text = w.text.as_str();
                COUNTS.contains(&text)
                    || NUMBERS.iter().any(|n| fits(n, var_name(text)))
                    || w.glob
                        && text.starts_with('[')
                        && (text.contains("]=") || text.contains("]+="))
            });
        self.steered |= words().any(|w| {
            w.text
                .split('=')
                .any(|part| self.t.steer.iter().any(|n| fits(n, var_name(part))))
        });
        self.unread |= line.contains(LATER)
            || s.pieces.iter().any(|p| {
                let sets = body(&p.words)
                    .first()
                    .or(p.words.first())
                    .is_some_and(|w| SETTERS.contains(&w.text.as_str()));
                p.words.iter().any(|w| {
                    (sets || w.text.contains('='))
                        && w.text
                            .split('=')
                            .any(|part| self.t.swaps.iter().any(|n| fits(n, var_name(part))))
                })
            });
        self.brought |= words().any(|w| BRINGERS.contains(&base(&w.text).as_str()));
        let moves = words().any(|w| MOVERS.iter().any(|m| has_word(&w.text, m)));
        let repeats = line.contains("()") || words().any(|w| REPEATS.contains(&w.text.as_str()));
        let fixed = fixed_vars(line, &s);
        let flood = self.flood.clone();
        let mut vars = BTreeMap::new();
        // 여기까지 있을 수 있었던 폴더 전부와, 지금 `&&` 이음 안에서의 폴더.
        let mut seen = at.cwds.clone();
        if moves && repeats && !seen.contains(&None) {
            // 되풀이되는 몸통에서는 뒤에 적힌 `cd` 가 먼저 돈 것일 수 있다.
            seen.push(None);
        }
        let mut here = at.clone();
        let mut piped = Vec::with_capacity(s.pieces.len());
        // 괄호 앞의 예약어가 받은 것까지 더한 앞 명령의 출력.
        let mut fronts: Vec<Option<Fed>> = Vec::with_capacity(s.pieces.len());
        for i in 0..s.pieces.len() {
            let fed = self.piped(&s, i, &fronts);
            let lead = leader(&s, i).and_then(|n| {
                let own = written(&s.pieces[n]);
                both(fronts[n].clone(), own, &mut self.work)
            });
            fronts.push(both(lead, fed.clone(), &mut self.work));
            piped.push(fed);
            // 이어 붙인 글이 상한을 넘었는지 본다.
            if !self.spend(0) {
                return;
            }
        }
        let Some(groups) = group_inputs(&s, &piped, &mut self.work) else {
            self.over = true;
            return;
        };
        let shown = s.nested_takes.contains(&true).then(|| shown(&s));
        if !self.spend(shown.as_ref().map_or(0, |(text, _)| text.len())) {
            return;
        }
        let nested = s.nested.iter().zip(&s.nested_at).zip(&s.nested_takes);
        for ((inner, &i), &takes) in nested {
            let mut inside = at.clone();
            inside.depth += 1;
            if moves {
                inside.cwds = vec![None];
            }
            let before = groups.get(i).and_then(Option::as_ref);
            inside.fed = self.handed(s.pieces.get(i), before.or(at.fed.as_ref()));
            if let Some((text, open)) = shown.as_ref().filter(|_| takes) {
                inside.fed = Some(self.taken(inside.fed, text, *open));
            }
            if self.over {
                return;
            }
            self.line(inner, &inside);
        }
        for (i, p) in s.pieces.iter().enumerate() {
            if p.join != Join::And {
                here.cwds = seen.clone();
            }
            let words: Vec<Word> = p.words.iter().map(|w| self.filled(w, &vars)).collect();
            for to in &p.writes {
                let to = self.filled(to, &vars);
                self.write(&to, &here);
            }
            if self.over {
                return;
            }
            if let Some((_, k, v)) = fixed.iter().find(|(n, _, _)| *n == i) {
                vars.insert(k.clone(), v.clone());
            }
            let mut argv = body(&words);
            while let Some(rest) = tail(&words, argv) {
                self.unread |= argv[0].is("repeat");
                argv = body(rest);
            }
            if let Some(next) = moved(argv, &here.cwds) {
                here.cwds = next;
                for c in &here.cwds {
                    if !seen.contains(c) {
                        seen.push(c.clone());
                    }
                }
                if seen.len() > MAX_CWDS {
                    seen = vec![None];
                    here.cwds = vec![None];
                }
                continue;
            }
            // `command cd`·`eval 'cd …'` 처럼 돌려 적었거나 다른 파일이 옮길 수 있으면 폴더를 모른다.
            if argv.first().is_some_and(|w| {
                matches!(w.text.as_str(), "source" | ".")
                    || (matches!(w.text.as_str(), "command" | "builtin" | "eval" | "trap")
                        && argv
                            .iter()
                            .any(|w| w.open || MOVERS.iter().any(|m| has_word(&w.text, m))))
            }) {
                here.cwds = vec![None];
                seen.push(None);
            }
            let fed = groups[i].as_ref().or(at.fed.as_ref());
            if fed.is_some_and(|f| f.unseen)
                && argv
                    .first()
                    .is_some_and(|w| self.runs_input(&base(&w.text)))
            {
                self.alarm(line);
            }
            let both: String;
            // 묶음을 여는 말보다 앞에 적은 입력은 묶음의 것이고, 그 묶음의 끝에 더 적었을 수 있다.
            let ended = after_end(&s, i);
            // `{ x <<< 글 } else {` 처럼 앞에서 닫힌 명령의 것이 묶음의 것으로 읽혔을 수도 있다.
            let ahead = before_group(p);
            let lost = |f: &&Fed| {
                let has = |own: &str| f.text.as_deref().is_some_and(|t| t.contains(own));
                ended || (ahead && !p.stdin.as_deref().is_none_or(has))
            };
            let merged = fed.filter(lost).cloned();
            let merged = merged.and_then(|f| self::both(Some(f), written(p), &mut self.work));
            if !self.spend(0) {
                return;
            }
            let fed = merged.as_ref().or(fed);
            let grouped = fed.is_some() && (ahead || ended);
            let input = if (p.stdin.is_some() || p.stdin_file) && !grouped {
                // zsh 는 `앞 명령 | x < 파일` 에서 둘 다 읽는다.
                let through = i > 0 && p.join == Join::Pipe && after_end(&s, i - 1);
                let before = if through { &groups[i] } else { &piped[i] }.as_ref();
                let text = match (p.stdin.as_deref(), before.and_then(|f| f.text.as_deref())) {
                    (Some(own), Some(before)) => {
                        if !self.spend(own.len() + before.len()) {
                            return;
                        }
                        both = format!("{before}\n{own}");
                        Some(both.as_str())
                    }
                    (own, before) => own.or(before),
                };
                Input {
                    text,
                    unseen: p.stdin_file || before.is_some(),
                    open: p.stdin_open || before.is_some_and(|f| f.open),
                }
            } else {
                fed.map_or_else(Input::default, |f| Input {
                    text: f.text.as_deref(),
                    // 여러 명령이 나눠 읽으면 누가 무엇을 읽는지 모른다.
                    unseen: f.unseen || (piped[i].is_none() && s.pieces.len() > 1),
                    open: f.open,
                })
            };
            let input = flood.as_ref().map_or(input, |f| Input {
                text: f.text.as_deref(),
                unseen: f.unseen,
                open: f.open,
            });
            self.command(argv, input, &here);
            // zsh 는 `{ 명령 } always { 명령 }`·`if { 명령 } { 명령 }` 처럼 `;` 없이도 묶음을 닫는다.
            // `[[ a && b ]] { 명령 }` 의 `[[` 는 앞 조각에 있다.
            let mut rest = argv;
            while let Some(n) = rest
                .windows(2)
                .position(|w| w[0].is("]]") || w[0].is("}") && (w[1].is("{") || w[1].is("always")))
            {
                rest = &rest[n + 1..];
                self.unread = true;
                here.cwds = vec![None];
                let next = &rest[usize::from(rest[0].is("always"))..];
                self.command(body(next), input, &here);
                if self.over {
                    return;
                }
            }
        }
    }

    /// 조각에 적힌 치환(`$( )`·`<( )`) 안의 명령이 받을 수 있는 입력 — 그 자리의 것이거나 그 조각에 적은 것이다.
    fn handed(&mut self, p: Option<&Piece>, before: Option<&Fed>) -> Option<Fed> {
        let own = p.filter(|p| p.stdin.is_some() || p.stdin_file);
        let Some(p) = own else {
            return before.map(|f| Fed {
                unseen: true,
                ..f.clone()
            });
        };
        let texts = [before.and_then(|f| f.text.as_deref()), p.stdin.as_deref()];
        let text = texts.into_iter().flatten().collect::<Vec<_>>().join("\n");
        self.spend(text.len());
        Some(Fed {
            text: Some(text.into()),
            unseen: true,
            open: p.stdin_open || before.is_some_and(|f| f.open),
        })
    }

    /// `>( )` 안의 명령이 받는 것 — 그 자리의 입력(`fed`)이 그대로 나왔거나, 줄이 낸 글(`text`)이다. 그것이 전부인지는 모른다.
    fn taken(&mut self, fed: Option<Fed>, text: &Rc<str>, open: bool) -> Fed {
        let had = fed.as_ref().and_then(|f| f.text.clone());
        let text = match had {
            Some(had) if !had.is_empty() => {
                self.spend(had.len() + text.len());
                format!("{had}\n{text}").into()
            }
            _ => text.clone(),
        };
        Fed {
            text: Some(text),
            unseen: true,
            open: open || fed.is_some_and(|f| f.open),
        }
    }

    /// 조각이 내는 글을 아는 만큼. `cat` 은 앞에서 받은 것(`front`)과 줄에 적은 것을 셸에 따라 하나만 또는 둘 다 낸다.
    fn output(&mut self, s: &Scan, i: usize, front: Option<&Fed>) -> Option<Fed> {
        let p = &s.pieces[i];
        let (mut text, open) = printed(p)?;
        let mut out = Fed {
            text: None,
            unseen: false,
            open,
        };
        if p.stdin.is_some() {
            out.unseen = p.stdin_file || front.is_some() || before_group(p) || after_end(s, i);
            out.open |= front.is_some_and(|f| f.open);
            if let Some(front) = front.and_then(|f| f.text.as_deref()) {
                text = format!("{front}\n{text}");
            }
        }
        if !self.spend(text.len()) {
            return None;
        }
        out.text = Some(text.into());
        Some(out)
    }

    /// 앞 명령의 출력을 받는 조각이면 그 출력. `fronts` 는 앞의 조각마다 받은 것이다.
    fn piped(&mut self, s: &Scan, i: usize, fronts: &[Option<Fed>]) -> Option<Fed> {
        let p = &s.pieces[i];
        let last = (p.join == Join::Pipe).then(|| i.checked_sub(1))??;
        // 괄호로 묶은 것의 출력은 마지막 명령의 것만이 아니다.
        if s.pieces[last].depth <= p.floor {
            let said = self.output(s, last, fronts[last].as_ref());
            return Some(Fed {
                unseen: said.as_ref().is_none_or(|f| f.unseen) || p.depth > p.floor,
                open: said.as_ref().is_some_and(|f| f.open),
                text: said.and_then(|f| f.text),
            });
        }
        // 읽히는 글만 모은다. 그것이 전부인지는 모른다.
        let mut from = last;
        while from > 0 && s.pieces[from].floor > p.floor {
            from -= 1;
        }
        if !self.spend((i - from) * WORD_COST) {
            return None;
        }
        let mut texts = Vec::new();
        for (n, front) in (from..i).zip(&fronts[from..i]) {
            texts.extend(self.output(s, n, front.as_ref()));
            if self.over {
                return None;
            }
        }
        let all: Vec<&str> = texts.iter().filter_map(|f| f.text.as_deref()).collect();
        Some(Fed {
            text: Some(all.join("\n").into()),
            unseen: true,
            open: texts.iter().any(|f| f.open),
        })
    }

    /// 표준 입력으로 받은 글을 실행할 수 있는 프로그램인가.
    fn runs_input(&self, prog: &str) -> bool {
        self.t.wrappers.iter().any(|w| w.program == prog)
            || [&self.t.shells, &self.t.interpreters]
                .iter()
                .any(|v| v.iter().any(|p| p == prog))
    }

    fn known(&self, prog: &str) -> bool {
        let has = |v: &[String]| v.iter().any(|p| p == prog);
        self.t
            .rules
            .iter()
            .any(|r| r.programs.iter().any(|p| fits(p, prog)))
            || self.t.wrappers.iter().any(|w| w.program == prog)
            || has(&self.t.shells)
            || has(&self.t.interpreters)
            || self.t.readers.iter().any(|r| has(&r.programs))
    }

    fn command(&mut self, argv: &[Word], input: Input, at: &At) {
        let Some(first) = argv.first() else {
            return;
        };
        let size: usize = argv.iter().map(|w| w.text.len() + WORD_COST).sum();
        if !self.spend(size + input.text.map_or(0, str::len)) {
            return;
        }
        self.again |= rereads(&base(&first.text), &argv[1..]);
        if GRAMMAR.contains(&first.text.as_str()) {
            return;
        }
        if first.open || first.glob {
            return self.blind(&joined(argv));
        }
        let prog = base(&first.text);
        if first.text.contains('/')
            && !BINS
                .iter()
                .any(|b| first.text.strip_prefix(b) == Some(prog.as_str()))
        {
            // 이름만 같은 파일일 수 있다 — 안에서 무엇을 하는지 줄에 없다.
            self.unread = true;
        }
        let args = &argv[1..];
        if prog == "set" && sets_unknown(args) {
            self.blind(&joined(argv));
        }
        if self.t.shells.contains(&prog) {
            return self.shell(&prog, args, input, at);
        }
        // 옵션 자리의 `{}` 는 셸이 여러 옵션으로 펼친다.
        if args.iter().any(|w| {
            w.glob && w.text.starts_with(['-', '{']) && w.text.replace("{}", "").contains('{')
        }) {
            self.blind(&joined(argv));
        }
        let wrapped = self.wrapped(&prog, args, input, at);
        let settled = self.rules(&prog, args, input, at);
        if !wrapped && !settled {
            self.blind(&self.plain(&prog, argv, input));
        }
    }

    /// 위험한 낱말을 찾을 글 — 사람이 읽을 글(커밋 메시지 등)은 뺀다.
    fn plain(&self, prog: &str, argv: &[Word], input: Input) -> String {
        let Some(prose) = self.t.prose.get(prog) else {
            return format!("{} {}", joined(argv), input.text.unwrap_or_default());
        };
        let mut out = String::new();
        let mut skip = false;
        for w in argv {
            let says = prose.iter().any(|f| flag_fits(f, &w.text));
            if !skip && !(says && w.text.contains('=')) {
                out.push_str(&w.text);
                out.push(' ');
            }
            skip = says && !w.text.contains('=');
        }
        out
    }

    fn shell(&mut self, prog: &str, args: &[Word], input: Input, at: &At) {
        let mut at = at.clone();
        at.depth += 1;
        at.fed = None;
        let inline = args
            .iter()
            .position(|w| bundle(&w.text).is_some_and(|b| b.contains('c')));
        // 먼저 읽을 파일이나 먼저 할 일을 정하는 옵션이 있을 수 있다(`--rcfile x`·`fish -C '…'`).
        if args[..inline.unwrap_or(args.len())].iter().any(|w| {
            bundle(&w.text).is_some_and(|b| b.contains('C'))
                || (w.text.starts_with("--") && !SHELL_OPTIONS.contains(&w.text.as_str()))
        }) {
            self.blind(&joined(args));
        }
        if let Some(i) = inline {
            if args[i].text.contains('o') {
                // `-co 이름 '…'` — 글의 자리가 밀린다.
                self.blind(&joined(args));
            }
            match args[i + 1..].iter().find(|w| !w.text.starts_with('-')) {
                Some(w) => {
                    // 채워 넣는 글이 명령을 더할 수 있다.
                    self.unread |= w.open;
                    at.fed = input.fed();
                    self.line(&w.text, &at);
                }
                None => self.unread = true,
            }
            if prog == "fish" {
                // 글 뒤에 적은 옵션도 받는다(`fish -c ls -C '…'`).
                let rest = &args[i + 1..];
                for (n, w) in rest.iter().enumerate().skip(1) {
                    if w.text.starts_with('-') {
                        self.blind(&w.text);
                        if let Some((_, text)) = w.text.split_once('=') {
                            self.line(text, &at);
                        }
                        if let Some(text) = rest.get(n + 1) {
                            self.line(&text.text, &at);
                        }
                    }
                }
            }
        } else if args.iter().any(|w| !w.text.starts_with('-') || w.open) {
            // 파일을 실행한다.
            self.blind(&joined(args));
        } else if let Some(text) = input.text {
            self.line(text, &at);
        } else {
            // 무엇을 읽어 실행하는지 줄에 없다.
            self.unread = true;
        }
        self.unread |= input.unseen || input.open;
    }

    /// 감싸는 프로그램이 스스로 하는 것 — 파일에 쓰거나, 줄에 없는 것을 실행하게 하는 옵션.
    fn wrapper_options(&mut self, prog: &str, args: &[Word], at: &At) {
        match prog {
            "time" | "gtime" => {
                let takes = ["-o", "--output", "-f", "--format"];
                for (name, value) in options(args, &takes, 0) {
                    if matches!(name, "-o" | "--output") {
                        self.write(&value, at);
                    }
                }
            }
            "ssh" => {
                for (name, value) in options(args, SSH_TAKES, 1) {
                    let key = value.text.to_lowercase();
                    match name {
                        "-E" => self.write(&value, at),
                        // 설정 파일과 부르는 라이브러리는 줄에 없다.
                        "-F" | "-I" => self.blind(&value.text),
                        "-o" if value.open
                            || ["command", "provider", "include"]
                                .iter()
                                .any(|k| key.contains(k)) =>
                        {
                            self.blind(&value.text);
                        }
                        _ => {}
                    }
                }
            }
            "env" => {
                // 프로그램을 찾는 폴더를 바꾼다(macOS).
                let takes = ["-P", "-S", "-u", "-C", "-a"];
                self.unread |= options(args, &takes, 0).iter().any(|(n, _)| *n == "-P");
            }
            "parallel" => {
                for (_, value) in options(args, &["--results", "--joblog"], usize::MAX) {
                    self.write(&value, at);
                }
            }
            // 화면에 나온 것을 파일로 남긴다.
            "script" => self.unread = true,
            "find" => {
                for w in args.windows(2) {
                    if w[0].text.starts_with("-fprint") || w[0].text == "-fls" {
                        self.write(&w[1], at);
                    }
                }
            }
            _ => {}
        }
    }

    /// 감싼 명령을 읽는다. 감싼 것이 무엇인지 알아보고 다 읽었으면 참이다.
    fn wrapped(&mut self, prog: &str, args: &[Word], input: Input, at: &At) -> bool {
        let Some(w) = self.t.wrappers.iter().find(|w| {
            w.program == prog
                && w.sub
                    .as_deref()
                    .is_none_or(|s| args.iter().any(|a| fits(s, &a.text)))
        }) else {
            return false;
        };
        let (line, remote, sub) = (w.line, w.remote, w.sub.as_deref());
        let mut at = at.clone();
        at.depth += 1;
        at.fed = if prog == "xargs" { None } else { input.fed() };
        let nested = at.remote;
        if at.depth > MAX_DEPTH {
            self.over = true;
            return false;
        }
        self.wrapper_options(prog, args, &at);
        if prog == "env"
            && let Some(text) = split_string(args)
        {
            // `-S` 의 글을 나눠 그 자리에 넣은 것이 실행된다. 그 안의 `\`·`${X}` 는 셸과 다르게 읽는다.
            if args.iter().any(|a| {
                a.text
                    .contains(['\\', '$', ';', '&', '|', '<', '>', '(', ')', '#', '`', '\n'])
            }) {
                self.blind(&joined(args));
            }
            self.line(&text, &at);
            return true;
        }
        at.remote |= remote;
        if remote {
            // 새 자리다 — 바깥이 시험용이었다는 근거도 따라가지 않는다.
            at.trial = false;
            at.cwds = vec![None];
        }
        // 감싼 명령 앞에 오는 이름의 수(기기·컨테이너). 더 있으면 모르는 프로그램의 인자를 명령으로 읽은 것이다.
        let names = usize::from(remote);
        // 이미지나 그 안의 프로그램이 무엇인지 모른다.
        self.unread |= remote
            && args
                .iter()
                .any(|a| matches!(a.text.as_str(), "run" | "debug"));
        let feeds = matches!(prog, "xargs" | "parallel");
        // 인자의 어떤 글자를 줄에 없는 것으로 바꿔 넣는가.
        let fills = feeds || prog == "find";
        if feeds && let Some(text) = input.text {
            // 줄에 적힌 글이 명령의 인자가 된다.
            self.alarm(text);
        }
        // 이름은 `exec` 같은 말 뒤에서부터 센다(`docker compose exec 이름 …`).
        let start = sub.map_or(0, |s| {
            args.iter()
                .position(|a| fits(s, &a.text))
                .map_or(0, |n| n + 1)
        });
        // 인자를 다시 셸 줄로 읽거나 명령이 여럿일 수 있는 것.
        let rejoins = matches!(
            prog,
            "ssh" | "eval" | "trap" | "find" | "parallel" | "watch" | "script"
        );
        let mut strays = 0;
        let mut found = false;
        let mut value = false;
        let mut shifted = false;
        // 감싼 명령의 자리를 옵션 문법으로 정하지 않는다 — 아는 프로그램 이름이 나오면 거기서부터 명령으로 읽는다.
        for i in 0..args.len() {
            if self.over {
                return false;
            }
            let a = &args[i];
            let after_option = std::mem::replace(&mut value, takes_value(prog, &a.text));
            let mut at = at.clone();
            shifted |= i > 0 && moves_first(&args[i - 1]);
            if shifted {
                at.cwds = vec![None];
            }
            if line && a.text.contains(char::is_whitespace) {
                at.trial |= !nested && self.trial_shell(prog, &args[..i]);
                self.unread |= a.open;
                if fills {
                    let Some(fed) = fed(prog, &args[..i], &args[i..=i]) else {
                        self.over = true;
                        return false;
                    };
                    self.line(&joined(&fed), &at);
                } else {
                    self.line(&a.text, &at);
                }
                found |= i >= start && strays == names;
            } else if a.open {
                self.blind(&a.text);
            } else if a.text != "."
                && !sub.is_some_and(|s| fits(s, &a.text))
                && self.known(&base(&a.text))
            {
                // 이름 자리다 — 컨테이너 이름이 아는 프로그램과 같을 수 있으니 여기서 멈추지 않는다.
                let name = i < start || strays < names;
                if name && i >= start && !after_option {
                    strays += 1;
                    if !nested
                        && matches!(prog, "docker" | "podman")
                        && self.trial_shell(prog, &args[..=i])
                    {
                        // 확인된 시험용 컨테이너의 이름이다.
                        continue;
                    }
                }
                at.trial |= !nested && self.trial_shell(prog, &args[..i]);
                let input = if prog == "xargs" {
                    Input::default()
                } else {
                    input
                };
                if fills {
                    let Some(mut argv) = fed(prog, &args[..i], &args[i..]) else {
                        self.over = true;
                        return false;
                    };
                    // 이름은 알아보았지만, 그 이름까지 바꿔 넣는 자리면 무엇이 도는지 모른다.
                    self.unread |= std::mem::take(&mut argv[0].open);
                    self.command(&argv, input, &at);
                } else {
                    self.command(&args[i..], input, &at);
                }
                if name {
                    continue;
                }
                let inner = base(&a.text);
                found |= !after_option && strays == names;
                // 감싸는 것이 또 나오면 그 뒤는 그쪽이 다 읽었다. 셸이 다시 나누지 않는 자리의 명령도 하나뿐이다.
                if self.t.shells.contains(&inner)
                    || self.t.wrappers.iter().any(|w| w.program == inner)
                    || (!rejoins && !after_option && strays == names)
                {
                    break;
                }
            } else if i >= start
                && !after_option
                && !a.text.starts_with('-')
                && (remote || !a.text.starts_with(|c: char| c.is_ascii_digit()))
                && assignment(a).is_none()
                && !sub.is_some_and(|s| fits(s, &a.text))
            {
                strays += 1;
            }
        }
        if prog == "find" {
            // `-exec` 바로 뒤가 명령이다.
            let mut runs = args
                .iter()
                .enumerate()
                .filter(|(_, a)| a.text.starts_with("-exec") || a.text.starts_with("-ok"))
                .map(|(i, _)| args.get(i + 1).is_some_and(|w| self.known(&base(&w.text))))
                .peekable();
            found = runs.peek().is_some() && runs.all(|known| known);
        }
        if line && let Some(text) = input.text {
            // `ssh host <<EOF`·`docker exec -i x sh <<EOF`
            if remote && !args.iter().any(|a| self.known(&base(&a.text))) {
                at.fed = None;
                self.line(text, &at);
            }
        }
        self.unread |= prog == "ssh" && (input.unseen || input.open);
        found
    }

    /// 감싼 명령이 확인된 시험용 컨테이너·클러스터 안에서 도는가. `lead` 는 감싼 명령 앞의 인자들이다.
    fn trial_shell(&mut self, prog: &str, lead: &[Word]) -> bool {
        if !self.spend(lead.len() * WORD_COST) {
            return false;
        }
        match prog {
            "docker" | "podman" => {
                let Some((exec, rest)) = lead.split_first() else {
                    return false;
                };
                if exec.text != "exec" {
                    return false;
                }
                let mut names = Vec::new();
                let mut it = rest.iter();
                while let Some(w) = it.next() {
                    match w.text.as_str() {
                        "-i" | "-t" | "-it" | "-ti" | "-d" => {}
                        "-u" | "-w" => {
                            it.next();
                        }
                        t if t.starts_with('-') || w.open => return false,
                        t => names.push(t),
                    }
                }
                // 컨테이너 이름 뒤에 다른 낱말이 있으면 아직 모르는 프로그램의 인자다 — 이름은 첫 낱말이다.
                names.first().is_some_and(|n| self.is_trial("container", n))
            }
            "kubectl" => self.trial_kube(lead),
            _ => false,
        }
    }

    /// 짧은 옵션의 묶음을 표에서 값을 받는 옵션까지 푸는 프로그램인가.
    fn splits(&self, prog: &str) -> bool {
        self.t.valued.contains_key(prog) || self.t.valued_first.contains_key(prog)
    }

    /// 인자마다 놓인 자리를 읽는다. 같은 글자의 옵션도 하위 명령의 앞과 뒤에서 값을 받는지가 다르다.
    fn slots(&self, prog: &str, args: &[Word]) -> Vec<Slot<'t>> {
        let t = self.t;
        let list = |key: &str| t.valued.get(key).map_or(&[][..], Vec::as_slice);
        let first = |key: &str| t.valued_first.get(key).map_or(&[][..], Vec::as_slice);
        let mut valued = [list(prog), &[][..], first(prog)];
        let (mut names, mut raw, mut value) = (0, false, false);
        let mut out = Vec::with_capacity(args.len());
        for w in args {
            let is_value = std::mem::take(&mut value);
            let named = !is_value && (raw || !w.text.starts_with('-') || w.text == "-");
            out.push(Slot {
                valued,
                value: is_value,
                named,
            });
            if named {
                names += 1;
                valued[2] = &[];
                if names == 1 {
                    let key = format!("{prog} {}", w.text);
                    valued[1] = list(&key);
                    valued[2] = first(&key);
                }
            } else if !is_value {
                raw |= w.text == "--";
                value = !raw && takes_next(&valued, &w.text);
            }
        }
        out
    }

    /// 묶어 적은 짧은 옵션을 한 글자씩 푼다(`-sSXPOST` → `-s -S -X POST`).
    fn split(&self, prog: &str, args: &[Word], slots: &[Slot]) -> Vec<Word> {
        if !self.splits(prog) {
            return args.to_vec();
        }
        let mut out = Vec::with_capacity(args.len());
        let mut raw = false;
        for (w, slot) in args.iter().zip(slots) {
            raw |= w.text == "--";
            let Some(letters) = w.text.strip_prefix('-') else {
                out.push(w.clone());
                continue;
            };
            if raw || letters.is_empty() || letters.starts_with('-') {
                out.push(w.clone());
                continue;
            }
            let first = out.len();
            for (i, c) in letters.char_indices() {
                let rest = &letters[i + c.len_utf8()..];
                // mysql 의 `-p` 뒤에 붙은 것은 비밀번호다.
                let secret = c == 'p' && matches!(prog, "mysql" | "mariadb");
                if secret || !(c.is_ascii_alphanumeric() || c == '#') {
                    out.push(word(format!("-{}", &letters[i..])));
                    break;
                }
                out.push(word(format!("-{c}")));
                if slot
                    .valued
                    .iter()
                    .copied()
                    .flatten()
                    .any(|v| v.strip_prefix('-') == Some(&letters[i..i + 1]))
                {
                    if !rest.is_empty() {
                        out.push(word(rest.strip_prefix('=').unwrap_or(rest).to_owned()));
                    }
                    break;
                }
            }
            for part in &mut out[first..] {
                part.open = w.open;
                part.glob = w.glob;
            }
        }
        out
    }

    fn is_trial(&self, what: &str, name: &str) -> bool {
        let want = format!("{what}:{name}");
        self.s.trial.contains(&want)
    }

    /// `--context` 를 딱 하나, 확인된 시험용으로 적었는가.
    fn trial_kube(&self, args: &[Word]) -> bool {
        let named = values(args, &["--context", "--kube-context"]);
        let moved = args.iter().any(|a| {
            a.open
                || ["--kubeconfig", "--cluster", "--server", "-s"]
                    .iter()
                    .any(|f| flag_fits(f, &a.text))
        });
        !moved && matches!(named.as_slice(), [one] if self.is_trial("kube", one))
    }

    /// 접속할 곳이나 하는 일을 바꿀 수 있는 옵션이 있는가 — 아는 긴 옵션이 아니거나 소켓을 가리킨다.
    fn odd_option(&self, prog: &str, args: &[Word]) -> bool {
        self.t.plain_options.get(prog).is_some_and(|plain| {
            args.iter().zip(self.slots(prog, args)).any(|(a, slot)| {
                let name = a.text.split('=').next().unwrap_or("");
                !slot.value
                    && (name.starts_with("-S")
                        || (name.len() > 2
                            && name.starts_with("--")
                            && !plain.iter().any(|p| p == name)))
            })
        })
    }

    fn trial_db(&self, prog: &str, args: &[Word]) -> bool {
        let split = self.splits(prog);
        if self.odd_option(prog, args) {
            return false;
        }
        if args.iter().any(|a| a.open || hidden_host(&a.text, split)) {
            return false;
        }
        let mut hosts = Vec::new();
        for a in args {
            if a.text.contains("://") {
                match host_of(&a.text) {
                    // 주소의 물음표 뒤로 호스트를 다시 정할 수 있다.
                    Some((h, p))
                        if !a.text.contains("host")
                            && !a.text.split_once('?').is_some_and(|(_, q)| {
                                ["port", "service", "%"].iter().any(|k| q.contains(k))
                            }) =>
                    {
                        hosts.push((h, p));
                    }
                    _ => return false,
                }
            } else if ["host", "hostaddr", "port", "service"]
                .iter()
                .any(|k| has_key(&a.text, k))
            {
                return false;
            }
        }
        for h in values(args, &["-h", "--host"]) {
            // mysql 의 `-p` 는 비밀번호다.
            let short = if matches!(prog, "mysql" | "mariadb") {
                "-P"
            } else {
                "-p"
            };
            let ports = values(args, &[short, "--port"]);
            if ports.len() > 1 {
                return false;
            }
            hosts.push((h, ports.first().cloned()));
        }
        let default = match prog {
            "mysql" | "mariadb" => "3306",
            "redis-cli" | "valkey-cli" => "6379",
            _ => "5432",
        };
        matches!(hosts.as_slice(), [(h, p)]
            if self.is_trial("db", &format!("{h}:{}", p.as_deref().unwrap_or(default))))
    }

    /// 접속할 곳을 따로 적었거나 적었는지 알 수 없는가.
    fn names_host(&self, prog: &str, args: &[Word]) -> bool {
        self.odd_option(prog, args)
            || !values(args, &["-h", "--host"]).is_empty()
            || args.iter().any(|a| {
                a.open
                    || hidden_host(&a.text, self.splits(prog))
                    || a.text.contains("://")
                    || ["host", "hostaddr", "service"]
                        .iter()
                        .any(|k| has_key(&a.text, k))
            })
    }

    /// 읽기만 하는 것으로 아는 명령인가.
    fn reads(&self, prog: &str, args: &[Word], pos: &[&Word], said: &str, open: bool) -> bool {
        let fit = if self.splits(prog) {
            flag_is
        } else {
            flag_fits
        };
        self.t.readers.iter().any(|r| {
            let exact = !r.sub.is_empty() || !r.unless.is_empty() || !r.unless_words.is_empty();
            r.programs.iter().any(|p| p == prog)
                && r.sub
                    .iter()
                    .enumerate()
                    .all(|(i, s)| pos.get(i).is_some_and(|w| !w.open && fits(s, &w.text)))
                && !(exact && (open || args.iter().any(|a| a.open)))
                && !r
                    .unless
                    .iter()
                    .any(|f| args.iter().any(|a| fit(f, &a.text)))
                && !r.unless_words.iter().any(|w| has_word(said, w))
        })
    }

    /// 옵션과 그 값을 뺀 인자들.
    fn positionals<'w>(&self, prog: &str, args: &'w [Word]) -> Vec<&'w Word> {
        let slots = self.slots(prog, args);
        args.iter()
            .zip(slots)
            .filter(|(w, slot)| slot.named && w.text != "--")
            .map(|(w, _)| w)
            .collect()
    }

    /// 표의 줄에 맞춘다. 줄이 대상까지 보았거나 읽기만 하는 명령이면 참이다.
    fn rules(&mut self, prog: &str, args: &[Word], input: Input, at: &At) -> bool {
        let t = self.t;
        let whole = args;
        let slots = self.slots(prog, whole);
        let split = self.split(prog, whole, &slots);
        if !self.spend(split.len().saturating_sub(args.len()) * WORD_COST) {
            return false;
        }
        let args = split.as_slice();
        let fit = if self.splits(prog) {
            flag_is
        } else {
            flag_fits
        };
        let rules: Vec<&Rule> = t
            .rules
            .iter()
            .filter(|r| r.programs.iter().any(|p| fits(p, prog)))
            .collect();
        let pos = self.positionals(prog, args);
        // `-X POST`·`-XPOST`·`--method=POST` 를 한 꼴로.
        let methods_in = |args: &[Word]| -> Vec<String> {
            values(args, &["-X", "--request", "--method"])
                .iter()
                .map(|m| format!("method:{}", m.to_uppercase()))
                .collect()
        };
        let methods = methods_in(args);
        let many = pos.iter().any(|w| {
            w.subst || w.text.contains(LATER) || (w.glob && w.text.contains(['*', '?', '[']))
        });
        let has = |want: &str| match want {
            MANY => many,
            FILES => pos.iter().any(|w| names_file(w)),
            OPEN => {
                pos.iter().any(|w| w.open)
                    || args.iter().enumerate().any(|(i, w)| {
                        w.open
                            && (w.text.starts_with("--url=")
                                || (i > 0 && args[i - 1].text == "--url"))
                    })
            }
            REMOTE => sends_away(args, &pos),
            _ => args.iter().any(|a| fit(want, &a.text)) || methods.iter().any(|m| m == want),
        };
        // 빼 주는 말은 묶음을 풀기 전의 낱말에 글자 그대로 있을 때만. 옵션이 아닌 꼴은 옵션의 값에서 찾지 않는다.
        let whole_methods = methods_in(whole);
        let whole_pos = self.positionals(prog, whole);
        let alone = t.alone.get(prog).map_or(&[][..], Vec::as_slice);
        let excused = |want: &str| {
            if want == SEVERAL {
                pos.iter().filter(|w| w.text.contains('/')).count() > 1
            } else if want.starts_with("method:") {
                !whole_methods.is_empty() && whole_methods.iter().chain(&methods).all(|m| m == want)
            } else if want.starts_with('-') {
                plainly(want, whole, &slots, alone)
            } else if let Some((key, _)) = want.split_once('=') {
                // 같은 칸을 여러 번 적으면 뒤의 것이 이긴다.
                let mut same = whole
                    .iter()
                    .filter(|w| w.text.split_once('=').is_some_and(|(k, _)| k == key))
                    .peekable();
                same.peek().is_some() && same.all(|w| !w.open && w.text == want)
            } else {
                [&pos, &whole_pos]
                    .iter()
                    .all(|pos| pos.iter().any(|w| !w.open && fits(want, &w.text)))
            }
        };
        let files = t.input_files.get(prog);
        if files.is_some_and(|f| input.unseen || f.iter().any(|f| has(f))) {
            self.unread = true;
        }
        let said = squeeze(&format!(
            "{} {}",
            joined(args),
            input.text.unwrap_or_default()
        ));
        // psql 의 `\c` 는 다른 DB 로 옮기고 `\!` 는 셸을 부른다 — 적힌 대상만 보고 괜찮다고 하지 않는다.
        // mysql 은 백슬래시 없이 낱말로도 부르고, 글자 자리에 `\n` 으로 줄을 바꿔 적을 수도 있다.
        let jumps = ["\\c", "\\!", "\\i"].iter().any(|m| said.contains(m))
            || matches!(prog, "mysql" | "mariadb")
                && (CLIENT_WORDS.iter().any(|w| has_word(&said, w))
                    || said.split('\\').skip(1).any(|m| !m.starts_with('g')));
        if jumps && files.is_some() {
            self.blind(&said);
        }
        // `\d` 말고는 파일에 쓰거나 셸을 부르는 것이 섞여 있고, 백틱은 어디서나 실행된다.
        let acts = said.contains('\\')
            && (said.contains('`') || said.split('\\').skip(1).any(|m| !m.starts_with('d')));
        if acts && rules.iter().any(|r| r.target == Target::Db) {
            for command in said.split('\\').skip(1) {
                self.blind(command);
            }
        }
        if matches!(prog, "curl" | "wget") {
            self.saves(prog, args, at);
            let named = values(args, &["--url"]);
            self.unread |= pos
                .iter()
                .map(|w| w.text.as_str())
                .chain(named.iter().map(String::as_str))
                .any(|url| !is_web(url));
        }
        // 다음 주소부터는 앞의 옵션이 닿지 않는다.
        let next = prog == "curl"
            && args.iter().any(|a| {
                a.text.starts_with("-:") || (a.text.len() > 4 && "--next".starts_with(&a.text))
            });
        let warned = rules.iter().any(|r| r.none.iter().any(|f| f == DANGER)) && {
            let text = squeeze(&self.plain(prog, whole, input));
            self.t.danger.iter().any(|d| text.contains(d.as_str()))
        };
        let mut listed = false;
        let mut spared = false;
        for r in rules {
            let mut upto = 0;
            let mut matched = true;
            for want in &r.sub {
                let found = pos[upto..]
                    .iter()
                    .position(|w| fits(want, &w.text.to_lowercase()));
                match found {
                    Some(n) if n == 0 || !r.lead => upto += n + 1,
                    _ => matched = false,
                }
            }
            if !matched
                || (!r.any.is_empty() && !r.any.iter().any(|f| has(f)))
                || (!next && !undone(&r.none, whole) && r.none.iter().any(|f| excused(f)))
                || (!r.sql.is_empty() && !r.sql.iter().any(|q| has_word(&said, q)))
            {
                continue;
            }
            if warned && r.none.iter().any(|f| f == DANGER) {
                self.danger = true;
                continue;
            }
            if !(jumps && r.target == Target::Db) && self.spared(r, prog, args, &pos[upto..], at) {
                spared = true;
                continue;
            }
            listed = true;
            // 묻지 않는 줄은 옵션을 다 읽었을 때만 믿는다.
            self.unread |= r.ask == Some(false)
                && whole
                    .iter()
                    .zip(&slots)
                    .any(|(w, slot)| !slot.value && may_be_option(w));
            self.hit(r);
        }
        if listed {
            return true;
        }
        if spared {
            // 대상은 괜찮아도 변수에 무엇이 들었는지는 모른다.
            self.unread |= input.open || args.iter().any(|w| w.open);
            return true;
        }
        self.reads(prog, args, &pos, &said, input.open)
    }

    /// curl·wget 이 받은 것을 적는 파일들.
    fn saves(&mut self, prog: &str, args: &[Word], at: &At) {
        let wget = prog == "wget";
        let has = |names: &[&str]| {
            args.iter()
                .any(|a| names.iter().any(|f| flag_is(f, &a.text)))
        };
        let here = if wget {
            // 적을 이름을 주지 않으면 지금 폴더에 적는다.
            self.unread |= has(WGET_FILES);
            !has(&["-O", "--output-document", "-P", "--directory-prefix"])
        } else {
            has(&["-O", "--remote-name*", "-J", "--remote-header-name"])
        };
        if here {
            self.write(&word("x".into()), at);
        }
        let to: &[&str] = if wget {
            &[
                "-O",
                "--output-document",
                "-o",
                "--output-file",
                "-a",
                "--append-output",
                "-P",
                "--directory-prefix",
            ]
        } else {
            &[
                "-o",
                "--output",
                "-D",
                "--dump-header",
                "-c",
                "--cookie-jar",
                "--ssl-sessions",
            ]
        };
        for (i, a) in args.iter().enumerate() {
            let value = |f: &str| match a.text.split_once('=') {
                Some((_, v)) if f.starts_with("--") => Some(Word {
                    text: v.to_owned(),
                    ..a.clone()
                }),
                _ => args.get(i + 1).cloned(),
            };
            if let Some(f) = to.iter().find(|f| flag_is(f, &a.text)) {
                if let Some(to) = value(f).filter(|t| t.text != "-") {
                    self.write(&to, at);
                }
            } else if !wget
                && let Some(f) = ["-w", "--write-out"].iter().find(|f| flag_is(f, &a.text))
                && let Some(form) = value(f)
            {
                // 꼴을 파일에서 읽거나, 꼴 안에서 적을 파일을 정한다.
                self.unread |= form.text.starts_with('@');
                for part in form.text.split("%output{").skip(1) {
                    let name = part.split('}').next().unwrap_or("");
                    let name = name.strip_prefix(">>").unwrap_or(name);
                    let to = Word {
                        text: name.to_owned(),
                        ..form.clone()
                    };
                    self.write(&to, at);
                }
            }
        }
    }

    /// 말은 걸렸지만 대상이 괜찮은가.
    fn spared(&self, r: &Rule, prog: &str, args: &[Word], rest: &[&Word], at: &At) -> bool {
        let here = !self.steered && !at.remote;
        match r.target {
            Target::Any => false,
            Target::Path if self.steered => false,
            Target::Path => at.trial || (!at.remote && self.all_made(r, prog, args, rest, at)),
            Target::Db => {
                (at.trial && !self.steered && !self.names_host(prog, args))
                    || (here && self.trial_db(prog, args))
            }
            Target::Kube => {
                (here && self.trial_kube(args))
                    || (!r.except.is_empty()
                        && !args.iter().any(|a| {
                            a.open
                                || flag_fits("-f", &a.text)
                                || flag_fits("-k", &a.text)
                                || flag_fits("--filename", &a.text)
                                || flag_fits("--kustomize", &a.text)
                        })
                        && rest.first().is_some_and(|first| {
                            let slashed = rest.iter().filter(|w| w.text.contains('/'));
                            std::iter::once(first).chain(slashed).all(|w| {
                                w.text.split(',').all(|k| {
                                    let k = k.split('/').next().unwrap_or("").to_lowercase();
                                    r.except.contains(&k)
                                })
                            })
                        }))
            }
            Target::Volume | Target::Container => {
                let what = if r.target == Target::Volume {
                    "volume"
                } else {
                    "container"
                };
                here && !redirected(args)
                    && !rest.is_empty()
                    && rest.iter().all(|w| !w.open && self.is_trial(what, &w.text))
            }
            Target::Compose => {
                here && !redirected(args)
                    && matches!(values(args, &["-p", "--project-name"]).as_slice(),
                    [one] if self.is_trial("compose", one))
            }
            Target::Url => {
                // `://` 가 없어도 옵션의 값이 아니면 주소다.
                let named = values(args, &["--url"]);
                let mut urls = rest
                    .iter()
                    .map(|w| w.text.as_str())
                    .chain(named.iter().map(String::as_str))
                    .peekable();
                // 프록시나 설정 파일을 거치면 적힌 주소로 가지 않을 수 있다.
                let detours: &[&str] = if prog == "wget" {
                    &["-e", "--execute", "-i", "--input-file", "--config"]
                } else {
                    &[
                        "-x",
                        "--proxy*",
                        "-K",
                        "--config",
                        "--resolve",
                        "--connect-to",
                        "--preproxy",
                        "--socks*",
                        "--unix-socket",
                        "--abstract-unix-socket",
                        "--expand-*",
                    ]
                };
                here && !detours
                    .iter()
                    .any(|f| args.iter().any(|a| flag_fits(f, &a.text)))
                    && urls.peek().is_some()
                    && urls
                        .all(|u| host_of(u).is_some_and(|(h, _)| self.t.local_hosts.contains(&h)))
            }
            Target::RepoOwnPublic | Target::RepoOtherPublic => {
                if self.steered {
                    return false;
                }
                let named = values(args, &["-R", "--repo"]);
                let from_path = args.iter().find_map(|w| {
                    let p = w.text.trim_start_matches('/').strip_prefix("repos/")?;
                    let mut it = p.splitn(3, '/');
                    Some(format!("{}/{}", it.next()?, it.next()?))
                });
                let repo = match (named.as_slice(), from_path) {
                    ([], None) if at.remote => Repo::Unknown,
                    ([], None) => (self.s.repo)(None),
                    ([], Some(p)) => (self.s.repo)(Some(&p)),
                    ([one], None) => (self.s.repo)(Some(one)),
                    _ => Repo::Unknown,
                };
                let want = if r.target == Target::RepoOwnPublic {
                    Repo::OwnPublic
                } else {
                    Repo::OtherPublic
                };
                repo != want && repo != Repo::Unknown
            }
        }
    }

    /// 지우는 폴더가 모두 이 턴이 만든 것인가.
    fn all_made(&self, r: &Rule, prog: &str, args: &[Word], rest: &[&Word], at: &At) -> bool {
        if self.brought {
            return false;
        }
        let dot = Word {
            text: ".".into(),
            ..Word::default()
        };
        // 다른 저장소를 가리키면 지금 폴더가 아니다.
        let elsewhere = prog == "git"
            && ["-C", "-c", "--git-dir", "--work-tree"]
                .iter()
                .any(|f| args.iter().any(|a| a.text.starts_with(f)));
        if elsewhere {
            return false;
        }
        let followed: Vec<Word>;
        let paths: Vec<&Word> = match r.paths {
            // git 은 이름의 뒤쪽만 맞아도 다른 작업 폴더를 고른다.
            Paths::All
                if prog == "git"
                    && !rest
                        .iter()
                        .all(|w| ["/", "./", "../"].iter().any(|p| w.text.starts_with(p))) =>
            {
                return false;
            }
            // git 은 링크를 따라가 가리킨 쪽을 지운다 — 끝에 `/` 를 붙여야 마지막 이름의 링크까지 푼다.
            Paths::All if prog == "git" => {
                followed = rest
                    .iter()
                    .map(|w| Word {
                        text: format!("{}/", w.text),
                        ..(*w).clone()
                    })
                    .collect::<Vec<_>>();
                followed.iter().collect()
            }
            Paths::All => rest.to_vec(),
            Paths::Leading => args
                .iter()
                .take_while(|w| !w.text.starts_with(['-', '(', '!']))
                .collect(),
            // 원본도 지우면 원본까지 본다.
            Paths::Last
                if args
                    .iter()
                    .any(|a| flag_fits("--remove-source-files", &a.text)) =>
            {
                rest.to_vec()
            }
            Paths::Last => {
                let pos = self.positionals(prog, args);
                // 바로 앞이 옵션이면 폴더가 아니라 그 옵션의 값일 수 있다.
                let led = args.windows(2).any(|w| {
                    w[0].text.starts_with('-')
                        && pos.last().is_some_and(|p| std::ptr::eq(*p, &w[1]))
                });
                if led {
                    return false;
                }
                pos.last().copied().into_iter().collect()
            }
            Paths::Cwd => std::iter::once(&dot).chain(rest.iter().copied()).collect(),
            Paths::Repo => {
                return at.cwds.iter().all(|c| {
                    let real = c.as_deref().filter(|c| c.starts_with('/'));
                    real.and_then(|c| (self.s.resolve)(&format!("{c}/")))
                        .and_then(|c| (self.s.root)(&c))
                        .is_some_and(|root| self.made(&word(root), None))
                });
            }
        };
        !paths.is_empty()
            && paths
                .iter()
                .all(|w| at.cwds.iter().all(|c| self.made(w, c.as_deref())))
    }

    fn made(&self, w: &Word, cwd: Option<&str>) -> bool {
        if w.open || w.text.is_empty() || w.text.contains(':') {
            return false;
        }
        if w.text == FRESH {
            return true;
        }
        if w.text.contains('\u{0}') {
            return false;
        }
        // 펼침은 마지막 이름에서만 — 가운데가 펼쳐지면 링크를 타고 나갈 수 있다.
        let text = if w.glob {
            let text = w.text.as_str();
            if w.text.contains('{') {
                return false;
            }
            let (dir, last) = text.rsplit_once('/').unwrap_or((".", text));
            if dir.contains(['*', '?', '[']) || last.starts_with('.') || w.text.ends_with('/') {
                return false;
            }
            format!("{dir}/x")
        } else {
            w.text.clone()
        };
        let full = if text.starts_with('/') {
            text
        } else {
            match cwd {
                Some(c) if c.starts_with('/') => format!("{c}/{text}"),
                _ => return false,
            }
        };
        let Some(real) = (self.s.resolve)(&full) else {
            return false;
        };
        let real = real.trim_end_matches('/');
        let clean = real.starts_with('/') && !real.split('/').any(|p| p == "..");
        clean
            && self.s.made.iter().any(|m| {
                let m = m.trim_end_matches('/');
                // `/`·`/tmp` 같은 꼭대기 폴더를 만든 턴은 없다.
                m.starts_with('/')
                    && m.matches('/').count() >= 2
                    && (real == m || real.strip_prefix(m).is_some_and(|r| r.starts_with('/')))
            })
    }
}

/// `cd` 류면 옮긴 뒤의 폴더들.
fn moved(argv: &[Word], cwds: &[Option<String>]) -> Option<Vec<Option<String>>> {
    let first = argv.first()?;
    if !MOVERS.contains(&first.text.as_str()) {
        return None;
    }
    let to = match &argv[1..] {
        [w] if first.text != "popd" && !w.open && !w.glob && !w.text.starts_with('-') => &w.text,
        _ => return Some(vec![None]),
    };
    if to.contains('\u{0}') || to.is_empty() {
        return Some(vec![None]);
    }
    if to.starts_with('/') {
        return Some(vec![Some(to.clone())]);
    }
    Some(
        cwds.iter()
            .map(|c| c.as_ref().map(|c| format!("{c}/{to}")))
            .collect(),
    )
}

/// git 의 브랜치·커밋 이름일 수 없는 글인가.
fn names_file(w: &Word) -> bool {
    let t = w.text.as_str();
    t == ".."
        || ["./", "../", "/", "~", FRESH].iter().any(|p| t.starts_with(p))
        || t.contains(['*', '?', '['])
        // `{a,b}` 는 셸이 여러 이름으로 펼친다. `@{1}` 은 그대로다.
        || (w.glob && t.split('{').skip(1).any(|t| t.contains(',') || t.contains("..")))
}

/// 이 인자가 폴더를 옮기고 시작하게 하는가(`env -C`·`sudo -D`·`sudo -i`).
fn moves_first(a: &Word) -> bool {
    ["-C", "-D", "-i", "--chdir", "--login", "--wd", "--workdir"]
        .iter()
        .any(|f| flag_fits(f, &a.text))
}

/// 감싸는 프로그램의 이 옵션이 다음 낱말을 값으로 받을 수 있는가.
fn takes_value(prog: &str, a: &str) -> bool {
    if prog == "xargs"
        && !a.starts_with("--")
        && let Some(letters) = a.strip_prefix('-')
        && let Some(n) = letters.find(['I', 'J', 'n', 'P', 'L', 'd', 's', 'a', 'E', 'R', 'S'])
    {
        // `-I%`·`-n1` 은 값이 이미 붙어 있다.
        return n + 1 == letters.len();
    }
    let alone: &[&str] = match prog {
        "sudo" | "doas" => &["-n", "-E", "-H", "-S", "-k", "-b", "-i", "-s"],
        "xargs" => &["-0", "-r", "-t", "-p", "-x"],
        "ssh" => &["-t", "-tt", "-T", "-n", "-N", "-q", "-A", "-4", "-6", "-v"],
        "env" => &["-i", "-0"],
        _ => &["-i", "-t", "-it", "-ti", "-d", "--rm", "-q"],
    };
    a.starts_with('-') && a != "--" && !a.contains('=') && !alone.contains(&a)
}

/// 이 옵션이 다음 낱말을 값으로 받는가. 묶은 짧은 옵션은 마지막 글자만 받는다.
fn takes_next(valued: &[&[String]; 3], a: &str) -> bool {
    let any = |want: &dyn Fn(&str) -> bool| valued.iter().copied().flatten().any(|v| want(v));
    let short = |c: char| any(&|v| v.strip_prefix('-').is_some_and(|v| v.chars().eq([c])));
    any(&|v| v == a) || bundle(a).is_some_and(|b| b.find(short).is_some_and(|i| i + 1 == b.len()))
}

/// 셸이 채운 뒤에 다른 옵션이 될 수 있는 낱말인가.
fn may_be_option(w: &Word) -> bool {
    let name = w.text.split('=').next().unwrap_or("");
    w.subst
        || w.open && (name.starts_with(['$', '`']) || name.starts_with('-') && name.contains('$'))
}

/// 마지막 인자(받는 쪽)가 다른 기기인가. 바로 앞이 옵션이면 그 값일 수 있어 어느 인자든 본다.
fn sends_away(args: &[Word], pos: &[&Word]) -> bool {
    let away = |w: &Word| {
        w.text
            .split('/')
            .next()
            .is_some_and(|host| host.contains(':'))
    };
    let known = || pos.iter().filter(|w| w.text != LATER);
    let Some(last) = known().next_back() else {
        return false;
    };
    let led = args
        .windows(2)
        .any(|w| w[0].text.starts_with('-') && std::ptr::eq(*last, &w[1]));
    away(last) || (led && known().any(|w| away(w)))
}

/// 다른 도커로 가는 옵션이 있는가.
fn redirected(args: &[Word]) -> bool {
    [
        "-H",
        "--host",
        "-c",
        "--context",
        "--config",
        "--connection",
        "--url",
        "--remote",
    ]
    .iter()
    .any(|f| args.iter().any(|a| flag_fits(f, &a.text)))
}

fn word(text: String) -> Word {
    Word {
        text,
        ..Word::default()
    }
}

/// `xargs`·`parallel` 이 실행할 명령 — 뒤에 붙을 인자와 바꿔 넣을 자리를 모르는 것으로 적는다. `lead` 는 그 앞의 인자들이다.
/// 바꿔 넣을 자리의 이름이 [`MAX_MARKS`] 보다 많으면 `None`.
///
/// `find` 는 `{}` 만 바꿔 넣고 뒤에 붙이지 않는다.
fn fed(prog: &str, lead: &[Word], argv: &[Word]) -> Option<Vec<Word>> {
    let find = prog == "find";
    // 바꿔 넣을 자리의 이름(`-I%`·`-I %`·`--replace=%`). 틀리게 더 찾아도 묻는 쪽으로만 기운다.
    let mut marks = vec![if find { "{}" } else { "{" }];
    for (i, a) in lead.iter().enumerate().filter(|_| !find) {
        let mark = if let Some((name, m)) = a.text.split_once('=')
            && name.len() > 2
            && "--replace".starts_with(name)
        {
            m
        } else if a.text == "--rpl" {
            // `--rpl '% 식'` — 첫 낱말이 이름이다.
            lead.get(i + 1)
                .and_then(|w| w.text.split_whitespace().next())
                .unwrap_or("")
        } else if let Some(n) = a
            .text
            .starts_with('-')
            .then(|| a.text.find(['I', 'i', 'J']))
            .flatten()
        {
            match &a.text[n + 1..] {
                "" => lead.get(i + 1).map_or("", |w| w.text.as_str()),
                m => m,
            }
        } else {
            ""
        };
        if !mark.is_empty() && !marks.contains(&mark) {
            marks.push(mark);
        }
        if marks.len() > MAX_MARKS {
            return None;
        }
    }
    let mut out = argv.to_vec();
    for w in &mut out {
        for m in &marks {
            if w.text.contains(m) {
                w.open = true;
                // 셸이 다시 읽을 글이면 그 안에서도 모르는 낱말이 되게 한다.
                if w.text.contains(char::is_whitespace) {
                    w.text = w.text.replace(m, &format!("{m}{LATER}"));
                }
            }
        }
    }
    for _ in 0..if find { 0 } else { LATER_ARGS } {
        out.push(Word {
            text: LATER.into(),
            open: true,
            ..Word::default()
        });
    }
    Some(out)
}

/// 묶거나 줄여 적은 호스트·포트 옵션 — 값을 뽑지 못한다. `split` 은 묶음을 이미 풀었는가.
fn hidden_host(a: &str, split: bool) -> bool {
    let short =
        !split && bundle(a).is_some_and(|b| !b.starts_with(['h', 'p']) && b.contains(['h', 'p']));
    let long = a.split('=').next().unwrap_or("");
    short
        || (long.starts_with("--ho") && long != "--host")
        || (long.starts_with("--po") && long != "--port")
}

/// `echo`·`printf` 가 내는 글과, 거기 셸이 채워 넣는 자리가 있는지. 다른 명령의 출력은 모른다.
fn printed(p: &Piece) -> Option<(String, bool)> {
    let argv = body(&p.words);
    let known = matches!(argv.first()?.text.as_str(), "echo" | "printf") || p.stdin.is_some();
    let cat = argv.first()?.text == "cat" && argv.len() == 1;
    match (&p.stdin, cat) {
        (Some(s), true) => Some((s.clone(), p.stdin_open)),
        _ if known && p.stdin.is_none() && !argv.iter().any(|w| w.open) => {
            let text = joined(&argv[1..]);
            // `\` 와 `printf` 의 `%` 는 다른 글자가 된다. 줄바꿈만 풀어 뒤의 명령이 보이게 한다.
            let turns = text.contains('\\')
                || (argv[0].text == "printf" && argv.get(1).is_some_and(|w| w.text.contains('%')));
            Some((text.replace("\\n", "\n"), turns))
        }
        _ => None,
    }
}

/// 줄에 적힌 것 중 출력으로 나올 수 있는 글 전부와, 거기 셸이 채워 넣는 자리가 있는지. 묶음의 끝이나 `exec` 에 적은 `>( )` 는 여러
/// 명령의 출력을 받으므로 조각을 가리지 않고 모은다.
fn shown(s: &Scan) -> (Rc<str>, bool) {
    let (mut all, mut open) = (Vec::new(), false);
    for p in &s.pieces {
        if let Some(text) = &p.stdin {
            all.push(text.clone());
            open |= p.stdin_open;
        }
        // 묶음을 여는 말이나 앞붙은 것이 남아 있어도 뒤의 글은 나온다.
        let says = |w: &Word| matches!(base(&w.text).as_str(), "echo" | "printf" | "print");
        if let Some(n) = p.words.iter().position(says) {
            let words = &p.words[n + 1..];
            let text = joined(words);
            open |= text.contains(['\\', '%']) || words.iter().any(|w| w.open);
            all.push(text.replace("\\n", "\n"));
        }
    }
    (all.join("\n").into(), open)
}

/// 옵션의 값들(`-n x`·`--name x`·`--name=x`·`-nx`).
fn values(args: &[Word], names: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, a) in args.iter().enumerate() {
        for n in names {
            if a.text == *n {
                out.extend(args.get(i + 1).map(|v| v.text.clone()));
            } else if let Some(v) = a.text.strip_prefix(n) {
                if let Some(v) = v.strip_prefix('=') {
                    out.push(v.to_owned());
                } else if !n.starts_with("--") {
                    out.push(v.to_owned());
                }
            }
        }
    }
    out
}

#[cfg(test)]
#[path = "hard_to_undo_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "hard_to_undo_table_tests.rs"]
mod table_tests;
