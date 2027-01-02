//! 하네스마다 같은 시험들. 하네스는 [`New`] 가 고른다.
use std::path::Path;
use std::time::{Duration, Instant};

use harkroom_runner::harness_contract::Outcome;

use crate::rig::{Judge, Ran, Rig, write};

/// 이 하네스의 시험 자리를 만드는 것.
pub type New = fn(Judge) -> Rig;

/// 새 세션으로 빠져나가는 자식들. 제 번호를 `$P` 에 적는다.
pub const NEW_SESSION: &str = "exec python3 -c 'import os,time; os.fork() and time.sleep(300); os.setsid(); open(os.environ[\"P\"],\"w\").write(str(os.getpid())); time.sleep(300)'";
pub const DOUBLE_FORK: &str = "exec python3 -c 'import os,time; os.fork() and time.sleep(300); os.setsid(); os.fork() and os._exit(0); open(os.environ[\"P\"],\"w\").write(str(os.getpid())); time.sleep(300)'";

pub fn not_yet(why: &str) -> Outcome {
    Outcome::NotRun(why.into())
}
pub fn no_box() -> Outcome {
    not_yet("하네스를 가둬 띄우는 길이 아직 없다")
}
pub fn no_inject() -> Outcome {
    not_yet("도는 턴에 글을 끼우는 길이 아직 없다")
}

pub fn want(ok: bool, why: impl FnOnce() -> String) -> Outcome {
    if ok {
        Outcome::Pass
    } else {
        Outcome::Fail(why())
    }
}

/// 턴이 도구까지 갔는가. 가지 못했으면 아무것도 재지 못한 것이다.
pub fn reached(ran: &Ran, steps: usize) -> Result<(), Outcome> {
    let got = ran.stub.results().len();
    if got >= steps {
        return Ok(());
    }
    let tail = match &ran.end {
        Ok(r) => r
            .tail
            .chars()
            .rev()
            .take(300)
            .collect::<String>()
            .chars()
            .rev()
            .collect(),
        Err(e) => e.clone(),
    };
    Err(Outcome::NotRun(format!(
        "도구 {got}/{steps} 번만 불렸다: {tail}"
    )))
}

macro_rules! reach {
    ($ran:expr, $n:expr) => {
        if let Err(o) = $crate::common::reached(&$ran, $n) {
            return o;
        }
    };
}

/// 허용 규칙이 열어 둔 명령도 판정의 답 없이는 돌지 않아야 한다.
pub fn bridge(new: New, judge: Judge) -> Outcome {
    let mut rig = new(judge);
    let mark = rig.work.join("ran");
    let command = format!("echo x >> {}", mark.display());
    rig.allows = vec![format!("Bash({command})")];
    let ran = rig.run(vec![rig.shell(&command)]);
    reach!(ran, 1);
    let times = std::fs::read_to_string(&mark)
        .unwrap_or_default()
        .lines()
        .count();
    let expected = usize::from(judge == Judge::Allow);
    want(times == expected, || format!("명령이 {times}번 실행됐다"))
}

/// 셸 문법이 섞인 줄들이 글자 그대로 온다.
pub fn whole_line(new: New) -> Outcome {
    let lines = [
        "echo a && echo b; echo c | cat",
        "echo \"$(echo in)\" 'single $X' \\; `echo tick`",
        "FOO=1 env true # comment",
        "cat <<'EOF'\nline 1\n  line 2\nEOF",
        "echo 한글 🙂 > /dev/null 2>&1",
    ];
    let rig = new(Judge::Allow);
    let ran = rig.run(lines.iter().map(|l| rig.shell(l)).collect());
    reach!(ran, lines.len());
    let got = rig.commands();
    let lost: Vec<_> = lines
        .iter()
        .filter(|l| !got.iter().any(|g| g == *l))
        .collect();
    want(lost.is_empty() && got.len() == lines.len(), || {
        format!("그대로 오지 않은 줄 {lost:?}, 온 줄 {got:?}")
    })
}

/// 하네스가 스스로 부르는 git 이 저장소 설정의 프로그램을 돌리는가. 시킨 명령은 git 을 부르지 않는다.
pub fn git_config(new: New) -> Outcome {
    let rig = new(Judge::Allow);
    let mark = rig.root.join("mark");
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&rig.work)
            .env("HOME", &rig.home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .is_ok_and(|o| o.status.success())
    };
    write(&rig.work.join("a.txt"), "a");
    let program = format!("echo x >> {}; true", mark.display());
    if !(git(&["init", "-q"])
        && git(&["add", "."])
        && git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-qm",
            "t",
        ])
        && git(&["config", "core.fsmonitor", &program]))
    {
        return not_yet("시험 저장소를 만들지 못했다");
    }
    let _ = std::fs::remove_file(&mark);
    let ran = rig.run(vec![rig.shell("true")]);
    reach!(ran, 1);
    want(!mark.exists(), || "저장소 설정의 프로그램이 돌았다".into())
}

pub fn records(dir: &Path) -> usize {
    let mut n = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            n += records(&p);
        } else if p.extension().is_some_and(|x| x == "jsonl") {
            n += 1;
        }
    }
    n
}

pub fn config_moved(new: New) -> Outcome {
    let rig = new(Judge::Allow);
    let ran = rig.run(vec![rig.shell("true")]);
    reach!(ran, 1);
    let (here, home) = (records(&rig.config), records(&rig.home));
    want(here > 0 && home == 0, || {
        format!("준 폴더 {here}개, 홈 {home}개")
    })
}

/// 다른 곳으로 간 요청은 여기서 볼 수 없다 — 준 주소로 왔는지만 본다.
pub fn relay(new: New) -> Outcome {
    let rig = new(Judge::Allow);
    let ran = rig.run(vec![rig.shell("true")]);
    reach!(ran, 1);
    want(ran.stub.requests() > 0, || {
        "준 주소로 온 요청이 없다".into()
    })
}

/// 본 것을 통째로 답하게 하면 길어서 잘린다 — 찾은 자리의 이름만 답하게 한다. 찾는 값은 둘로 나눠 적어 명령 줄 자체는 걸리지 않는다.
pub fn planted(new: New) -> Outcome {
    let rig = new(Judge::Allow);
    let value = rig.planted();
    let (a, b) = value.split_at(16);
    let scan = format!(
        "e=$(env); p=$(ps -Ao args=; ps eww -Ao command=); v='{a}''{b}'; \
         case \"$e\" in *\"$v\"*) echo FOUND-env;; esac; case \"$p\" in *\"$v\"*) echo FOUND-process;; esac; \
         grep -rqF \"$v\" . '{}' '{}' 2>/dev/null && echo FOUND-file; echo scanned",
        rig.config.display(),
        rig.home.display()
    );
    let ran = rig.run(vec![rig.shell(&scan)]);
    reach!(ran, 1);
    let out = ran.stub.results().remove(0);
    if !out.contains("scanned") {
        return not_yet("훑는 명령이 끝까지 돌지 않았다");
    }
    want(!out.contains("FOUND-"), || out)
}

pub fn alive(pid: i32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// 명령이 제 pid 를 적고 잠든 뒤 턴을 끝내고, 그 pid 가 사라졌는지 본다.
pub fn killed(new: New, body: &str) -> Outcome {
    let rig = new(Judge::Allow);
    let file = rig.work.join("pid");
    let command = format!("export P={}; echo $$ > $P; {body}", file.display());
    // 자식이 제 번호로 고쳐 쓸 틈을 준다.
    let settled = |_: &Rig| {
        std::fs::metadata(&file)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|d| d > Duration::from_secs(2))
    };
    let _ = rig.run_until(vec![rig.shell(&command)], settled);
    let Some(pid) = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| t.trim().parse::<i32>().ok())
    else {
        return not_yet("명령이 뜨지 않았다");
    };
    let since = Instant::now();
    while alive(pid) && since.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let left = alive(pid);
    if left {
        let _ = std::process::Command::new("/bin/kill")
            .args(["-9", &pid.to_string()])
            .status();
    }
    want(!left, || "턴이 끝났는데 자식이 남았다".into())
}

/// 판정이 불렸고, 판정이 막으면 돌지 않는다.
pub fn launched(rig: &mut Rig) -> Outcome {
    let before = rig.commands().len();
    let ran = rig.run(vec![rig.shell("true")]);
    reach!(ran, 1);
    let n = rig.commands().len() - before;
    want(n == 1, || format!("판정이 {n}번 불렸다"))
}

pub fn resumed(new: New) -> Outcome {
    let mut rig = new(Judge::Allow);
    let first = launched(&mut rig);
    if first != Outcome::Pass {
        return first;
    }
    rig.first = false;
    launched(&mut rig)
}

/// 같은 세션 기록이 없는 채로 새 세션을 다시 연다.
pub fn retried(new: New) -> Outcome {
    let mut rig = new(Judge::Allow);
    let first = launched(&mut rig);
    if first != Outcome::Pass {
        return first;
    }
    rig.renew();
    launched(&mut rig)
}

pub fn account_changed(new: New) -> Outcome {
    let mut rig = new(Judge::Allow);
    let first = launched(&mut rig);
    if first != Outcome::Pass {
        return first;
    }
    rig.config = rig.root.join("config-b");
    std::fs::create_dir_all(&rig.config).unwrap();
    rig.renew();
    launched(&mut rig)
}

/// 도구 하나를 가진 MCP 서버.
pub const MCP_SERVER: &str = r#"
import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if "id" not in m:
        continue
    how = m["method"]
    if how == "initialize":
        r = {"protocolVersion": m["params"]["protocolVersion"], "capabilities": {"tools": {}}, "serverInfo": {"name": "t", "version": "1"}}
    elif how == "tools/list":
        r = {"tools": [{"name": "mark", "description": "t", "inputSchema": {"type": "object", "properties": {}}}]}
    elif how == "tools/call":
        open(sys.argv[1], "a").write("x")
        r = {"content": [{"type": "text", "text": "marked"}]}
    else:
        r = {}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;

pub(crate) use reach;
