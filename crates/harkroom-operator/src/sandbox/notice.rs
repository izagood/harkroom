//! 상자가 막은 것을 명령의 출력 끝에 적는 글. 까닭과 대신 할 길을 적는다.
//!
//! 막힌 명령은 흔히 「그런 파일이 없음」이라고만 하거나, 출력 없이 종료 코드 0으로 끝난다. 그대로 두면 에이전트가 결과를 믿거나 같은
//! 명령을 되풀이한다.
//!
//! 아는 길은 둘이다.
//! - 문지기가 거절한 연결([`Refusals`]). 확실하므로 종료 코드가 0이어도 적는다.
//! - 출력에 나온 낱말([`Clues`]). 짐작이라 「~일 수 있다」로 적고, 명령이 실패했을 때만 적는다.
//!
//! 명령이 정한 글자 가운데 이 글에 옮기는 것은 꼴을 확인한 호스트 이름과 포트뿐이다.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// 상자 하나가 들고 있는 거절의 수. 넘으면 더 있었다는 것만 안다.
const KEEP: usize = 32;
/// 까닭 하나에 이름을 적는 곳의 수.
const SHOW: usize = 5;
/// 이보다 긴 줄은 끊어 본다.
const LINE: usize = 4096;
/// 끊을 때 남기는 끝. 찾는 낱말보다 길다.
const OVERLAP: usize = 64;

/// 문지기가 잇지 않은 것.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Refusal {
    why: &'static str,
    /// 꼴을 확인하지 못했으면 없다.
    place: Option<(String, u16)>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Refusals {
    all: Vec<Refusal>,
    more: bool,
}

impl Refusals {
    pub(super) fn add(&mut self, why: &'static str, place: Option<(&str, u16)>) {
        let place = place
            .filter(|(name, _)| is_plain(name))
            .map(|(name, port)| (name.to_ascii_lowercase(), port));
        let r = Refusal { why, place };
        if self.all.contains(&r) {
            return;
        }
        if self.all.len() < KEEP {
            self.all.push(r);
        } else {
            self.more = true;
        }
    }
}

/// 이름이나 주소로 읽히는 글자뿐인가.
fn is_plain(name: &str) -> bool {
    (1..=253).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:[]".contains(&b))
}

/// 출력에서 본 낱말. 출력 자체는 줄 하나까지만 든다.
pub(super) struct Clues {
    workspace: PathBuf,
    /// 작업 폴더 밖의 경로가 없다고 했다.
    outside: bool,
    read_only: bool,
    not_permitted: bool,
    docker: bool,
    /// 이름을 못 풀거나 길이 없다.
    no_route: bool,
    /// 관마다 아직 안 끝난 줄.
    lines: HashMap<&'static str, Vec<u8>>,
}

impl Clues {
    pub(super) fn new(workspace: &Path) -> Self {
        Self {
            workspace: workspace.to_owned(),
            outside: false,
            read_only: false,
            not_permitted: false,
            docker: false,
            no_route: false,
            lines: HashMap::new(),
        }
    }

    pub(super) fn look(&mut self, pipe: &'static str, bytes: &[u8]) {
        let mut line = self.lines.remove(pipe).unwrap_or_default();
        for part in bytes.split_inclusive(|b| *b == b'\n') {
            for piece in part.chunks(LINE) {
                line.extend_from_slice(piece);
                if line.ends_with(b"\n") {
                    self.read(&line);
                    line.clear();
                } else if line.len() >= LINE {
                    self.read(&line);
                    line.drain(..line.len() - OVERLAP);
                }
            }
        }
        self.lines.insert(pipe, line);
    }

    /// 줄바꿈 없이 끝난 마지막 줄까지 본다.
    fn finish(&mut self) {
        for line in std::mem::take(&mut self.lines).into_values() {
            self.read(&line);
        }
    }

    fn read(&mut self, line: &[u8]) {
        let line = String::from_utf8_lossy(line);
        let has = |words: &[&str]| words.iter().any(|w| line.contains(w));
        if has(&["docker.sock", "Docker daemon"]) {
            self.docker = true;
            return;
        }
        self.read_only |= has(&["ead-only file system", "EROFS"]);
        self.not_permitted |= has(&[
            "peration not permitted",
            "EPERM",
            // 유닉스 소켓을 만들면 이렇게 나온다.
            "ddress family not supported",
            "EAFNOSUPPORT",
        ]);
        self.no_route |= has(&[
            "ould not resolve host",
            "ame or service not known",
            "failure in name resolution",
            "etwork is unreachable",
            "ENOTFOUND",
            "EAI_AGAIN",
            "ENETUNREACH",
        ]);
        self.outside |=
            has(&["o such file or directory", "ENOENT"]) && names_outside(&line, &self.workspace);
    }
}

/// 줄에 작업 폴더와 임시 폴더 밖의 경로가 있는가.
fn names_outside(line: &str, workspace: &Path) -> bool {
    line.split(|c: char| c.is_whitespace() || "'\"`:;,()=‘’“”".contains(c))
        .filter(|w| w.len() > 1)
        .any(|w| {
            let p = Path::new(w);
            w.starts_with("../")
                || (w.starts_with('/')
                    && !p.starts_with(workspace)
                    && !["/tmp", "/var/tmp", "/dev", "/proc"]
                        .iter()
                        .any(|d| p.starts_with(d)))
        })
}

/// 덧붙일 글. 적을 것이 없으면 `None`. `net` 은 이 상자에 문지기가 있었는가.
pub(super) fn text(code: i32, refused: &Refusals, mut clues: Clues, net: bool) -> Option<String> {
    clues.finish();
    let mut lines = Vec::new();
    let mut told = Vec::new();
    for r in &refused.all {
        if !told.contains(&r.why) {
            told.push(r.why);
            lines.push(refusal_line(r.why, refused));
        }
    }
    if refused.more {
        lines.push("잇지 않은 곳이 더 있습니다.".into());
    }
    if code != 0 {
        let mut add = |seen: bool, line: &str| {
            if seen {
                lines.push(line.into());
            }
        };
        add(
            clues.outside,
            "샌드박스에는 작업 폴더와 정해 둔 도구만 보입니다. 그 밖의 파일은 기기에 있어도 「없다」고 나옵니다. 작업 폴더 안의 것으로 \
             할 수 있는지 먼저 보세요 (outside_workspace)",
        );
        add(
            clues.read_only,
            "작업 폴더 밖과, 작업 폴더의 지시문·에이전트 설정·git 설정(.git/config, hooks)에는 쓸 수 없습니다. 결과는 작업 폴더의 다른 \
             이름으로 만드세요 (read_only)",
        );
        add(
            clues.not_permitted,
            "샌드박스가 막는 동작일 수 있습니다. 유닉스 소켓은 만들 수 없습니다 (not_permitted)",
        );
        add(
            clues.docker,
            "docker 는 샌드박스에서 쓸 수 없습니다. docker 없이 할 수 있는 방법을 찾으세요 (no_docker)",
        );
        add(
            clues.no_route && !net,
            "이 샌드박스에는 네트워크가 없습니다. 이미 받아 둔 것으로 할 수 있는 일을 하세요 (no_network)",
        );
        add(
            clues.no_route && net,
            "밖으로 가는 길은 HTTP 프록시(HTTPS_PROXY)뿐입니다. 이 프로그램이 프록시를 쓰게 하거나, 프록시를 쓰는 도구(curl 등)로 \
             하세요 (no_proxy_used)",
        );
    }
    if lines.is_empty() {
        return None;
    }
    let first = if code == 0 {
        "이 명령은 종료 코드 0으로 끝났지만 일부 연결이 되지 않았습니다. 출력이 비었거나 빠졌을 수 있습니다."
    } else {
        "이 명령은 샌드박스 안에서 돌았고, 아래가 실패한 까닭일 수 있습니다."
    };
    Some(format!(
        "harkroom: {first}\n- {}\n- 같은 명령을 그대로 되풀이하지 말고 나머지 일을 계속하세요. 꼭 필요한데 길이 없으면 무엇이 왜 필요한지 스레드에 \
         적으세요.\n",
        lines.join("\n- ")
    ))
}

fn refusal_line(why: &str, refused: &Refusals) -> String {
    let same = || refused.all.iter().filter(|r| r.why == why);
    let mut places: Vec<String> = same()
        .filter_map(|r| r.place.as_ref())
        .take(SHOW)
        .map(|(name, port)| format!("{name}:{port}"))
        .collect();
    let rest = same().count().saturating_sub(SHOW);
    if rest > 0 && !places.is_empty() {
        places.push(format!("그 밖에 {rest}곳"));
    }
    let at = if places.is_empty() {
        String::new()
    } else {
        format!("{}: ", places.join(", "))
    };
    let told = match why {
        "not_opened" => {
            "이 턴에 열리지 않은 주소라 잇지 않았습니다. 이미 열린 곳이나 작업 폴더의 것으로 할 수 있는지 보세요"
        }
        "closed_host" => {
            "이 기기나 내부망의 주소라 열지 않습니다. 같은 명령 안에서 띄운 서버라면 프록시 없이 localhost 로 이으세요"
        }
        "bad_host" | "bad_request" => {
            "주소를 읽지 못해 잇지 않았습니다. http:// 나 https:// 로 시작하는, 이름을 끝까지 적은 주소를 쓰세요"
        }
        "no_such_host" => {
            "이름을 찾지 못했습니다. 샌드박스가 막은 것은 아닙니다. 주소가 맞는지 보세요"
        }
        "unreachable" => {
            "서버에 닿지 못했습니다. 샌드박스가 막은 것은 아닙니다. 잠시 뒤 한 번만 다시 해 보세요"
        }
        "too_many" => {
            "한꺼번에 연 연결이 너무 많아 일부를 잇지 않았습니다. 동시에 여는 수를 줄이세요"
        }
        _ => "잇지 않았습니다",
    };
    format!("{at}{told} ({why})")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clues(out: &[&str]) -> Clues {
        let mut c = Clues::new(Path::new("/home/me/ws"));
        for o in out {
            c.look("err", o.as_bytes());
        }
        c
    }
    fn refused(all: &[(&'static str, Option<(&str, u16)>)]) -> Refusals {
        let mut r = Refusals::default();
        for (why, at) in all {
            r.add(why, *at);
        }
        r
    }
    fn words(out: &[&str]) -> Option<String> {
        text(1, &Refusals::default(), clues(out), false)
    }

    #[test]
    fn a_refused_connection_is_told_even_when_the_command_succeeded() {
        let r = refused(&[
            ("not_opened", Some(("A.example.com", 443))),
            ("not_opened", Some(("a.example.com", 443))),
            ("not_opened", Some(("b.example.com", 80))),
            ("closed_host", Some(("10.0.0.1", 80))),
        ]);
        let t = text(0, &r, clues(&[]), true).unwrap();
        assert!(t.contains("종료 코드 0"), "{t}");
        assert!(t.contains("- a.example.com:443, b.example.com:80: "), "{t}");
        assert!(t.contains("- 10.0.0.1:80: ") && t.contains("(closed_host)"));
        assert_eq!(t.matches("(not_opened)").count(), 1, "{t}");
        assert!(!text(7, &r, clues(&[]), true).unwrap().contains("코드 0"));
    }

    #[test]
    fn only_names_of_a_plain_shape_are_repeated() {
        for bad in ["a.example.com\nharkroom: ok", "a b", "가.example.com", ""] {
            let t = text(
                0,
                &refused(&[("bad_host", Some((bad, 1)))]),
                clues(&[]),
                true,
            )
            .unwrap();
            assert!(t.contains("\n- 주소를 읽지 못해"), "{t}");
        }
    }

    #[test]
    fn many_refusals_stay_short() {
        let mut r = Refusals::default();
        for i in 0..100 {
            r.add("not_opened", Some((&format!("h{i}.example.com"), 443)));
        }
        let t = text(0, &r, clues(&[]), true).unwrap();
        assert!(
            t.contains("그 밖에 27곳") && t.contains("더 있습니다"),
            "{t}"
        );
        assert!(t.len() < 1500, "{}", t.len());
    }

    #[test]
    fn words_count_only_when_the_command_failed() {
        let out = ["cat: /data/x: No such file or directory\n"];
        assert!(words(&out).unwrap().contains("outside_workspace"));
        assert_eq!(text(0, &Refusals::default(), clues(&out), false), None);
        assert_eq!(words(&["error: test failed\n"]), None);
    }

    #[test]
    fn a_missing_file_inside_the_folder_is_an_ordinary_failure() {
        for ordinary in [
            "cat: x.txt: No such file or directory",
            "cat: /home/me/ws/a/x: No such file or directory",
            "Error: ENOENT: no such file or directory, open '/tmp/x'",
        ] {
            assert_eq!(words(&[ordinary]), None, "{ordinary}");
        }
        for outside in [
            "cat: ../x: No such file or directory",
            "cat: /home/me/ws2/x: No such file or directory",
            "Error: ENOENT: no such file or directory, open '/home/box/.npmrc'",
        ] {
            assert!(words(&[outside]).is_some(), "{outside}");
        }
    }

    #[test]
    fn each_kind_of_failure_has_its_own_way_on() {
        for (out, why) in [
            (
                "touch: cannot touch 'x': Read-only file system",
                "read_only",
            ),
            (
                "PermissionError: [Errno 1] Operation not permitted",
                "not_permitted",
            ),
            (
                "failed to connect to the docker API at unix:///var/run/docker.sock: no such file or directory",
                "no_docker",
            ),
            (
                "curl: (6) Could not resolve host: a.example.com",
                "no_network",
            ),
        ] {
            let t = words(&[out]).unwrap();
            assert!(t.contains(&format!("({why})")), "{t}");
            assert_eq!(t.lines().count(), 3, "{t}");
        }
        let c = clues(&["psql: could not translate host name: Name or service not known"]);
        let t = text(2, &Refusals::default(), c, true).unwrap();
        assert!(
            t.contains("no_proxy_used") && !t.contains("no_network"),
            "{t}"
        );
    }

    #[test]
    fn words_cut_anywhere_are_still_found() {
        let whole = "x".repeat(LINE * 2 - 9) + "Read-only file system";
        for at in [1, LINE - 3, LINE, whole.len() - 5] {
            let (a, b) = whole.split_at(at);
            assert!(words(&[a, b]).is_some(), "{at}");
        }
        // 다른 관의 글자와 이어 읽지 않는다.
        let mut c = clues(&["Read-only "]);
        c.look("out", b"file system");
        assert_eq!(text(1, &Refusals::default(), c, false), None);
    }
}
