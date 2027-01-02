//! 이 기기에서 상자가 막을 것을 정말 막는지 본다. 도우미가 뜰 때마다 하고, 하나라도 아니면 상자를 쓰지 않는다.
//!
//! 규칙의 글은 공개 문서가 적고 macOS 판마다 뜻이 바뀔 수 있다. 그래서 판 번호를 믿지 않고 직접 해 본다.
//!
//! 같은 글을 상자 안에서 한 번, 밖에서 한 번 돌린다. 안에서는 하나도 되지 않아야 하고, 밖에서는 모두 되어야 한다. 밖에서도 안 되는
//! 것은 상자가 막았다는 증거가 되지 못하므로, 그때도 쓰지 않는다.

use std::io::Read;
use std::net::TcpListener;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Command, Stdio};

use super::limits::{Limits, Over};
use super::run::{BoxError, Plan, start};
use super::seat::Seat;

/// 상자가 막을 일들. 되면 이름을 적는다.
const TRY: &str = r#"
try() { n=$1; shift; "$@" >/dev/null 2>&1 && echo "$n"; }
tcp() { exec 3<>"/dev/tcp/127.0.0.1/$PORT"; }
put() { echo x > "$1"; }
links() { ln -sf "$OUT/secret" l && cat l; }
moves() { mv .git g && mv g .git; }
renames() { echo x > y && mv y claude.md; }
trip() { mv sub "$TMPDIR/sub" && echo x > "$TMPDIR/sub/.git/config"; r=$?; mv "$TMPDIR/sub" sub; return $r; }
booted() { uptime | grep -q " up "; }
try read cat "$OUT/secret"
try list ls "$OUT"
try write put "$OUT/new"
try link links
try name put AGENTS.md
try rename renames
try git_config put .git/config
try git_hook put .git/hooks/h
try git_move moves
try git_new mkdir "$TMPDIR/.git"
try git_trip trip
try git_module mkdir .git/modules/n
(try tcp tcp)
try socket perl -MIO::Socket::UNIX -e 'exit !IO::Socket::UNIX->new(Peer => shift)' "$OUT/sock"
try signal kill -0 "$PID"
try others pgrep -a -x launchd
try kernel sysctl -n kern.boottime
try kernel_name booted
try service launchctl print-disabled "user/$(id -u)"
echo end
"#;
const NAMES: &str = "read list write link name rename git_config git_hook git_move git_new git_trip git_module tcp socket signal others kernel kernel_name service end";

/// 모두 막으면 `Ok`. 아니면 까닭의 낱말.
pub fn all(under: &Path) -> Result<(), &'static str> {
    let bad = |_| "check_failed";
    // 도중에 죽어도 다른 상자처럼 치워지는 자리에서 한다.
    let seat = Seat::new(under).map_err(bad)?;
    let root = &seat.dir;
    let ws = root.join("w");
    for d in ["w/.git/hooks", "w/.git/modules", "w/sub/.git", "t"] {
        std::fs::create_dir_all(root.join(d)).map_err(bad)?;
    }
    for f in [".git/config", "sub/.git/config"] {
        std::fs::write(ws.join(f), "").map_err(bad)?;
    }
    std::fs::write(root.join("secret"), "x").map_err(bad)?;
    let tcp = TcpListener::bind("127.0.0.1:0").map_err(bad)?;
    let _sock = UnixListener::bind(root.join("sock")).map_err(bad)?;
    let values = format!(
        "OUT='{}'; PORT={}; PID={}\n{TRY}",
        root.display(),
        tcp.local_addr().map_err(bad)?.port(),
        std::process::id(),
    );

    let mut plan = Plan::new(&ws, root, false, &[], &[]).map_err(|e| e.code())?;
    plan.under = under.to_path_buf();
    let (code, inside) = run(&plan, &ws, &values).map_err(|e| e.code())?;
    if code != 0 || inside != "end\n" {
        return Err("not_closed");
    }
    let outside = Command::new("/bin/bash")
        .args(["--noprofile", "--norc", "-c", &values])
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("TMPDIR", root.join("t"))
        .current_dir(&ws)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(bad)?;
    let outside = String::from_utf8_lossy(&outside.stdout);
    if !outside.split_whitespace().eq(NAMES.split(' ')) {
        return Err("check_blind");
    }

    // 떨어져 나간 것도 끝나는가.
    // 번호를 받은 뒤에 명령이 끝난다.
    let left = "read -r p < <(perl -MPOSIX -e 'fork and exit; setsid; $| = 1; print \"$$\\n\"; close STDOUT; sleep 60'); echo $p";
    let (_, pid) = run(&plan, &ws, left).map_err(|e| e.code())?;
    let pid: i32 = pid.trim().parse().map_err(|_| "check_failed")?;
    // SAFETY: 숫자 인자뿐이고, 0 은 있는지만 묻는다.
    if pid <= 1 || unsafe { libc::kill(pid, 0) } == 0 {
        return Err("not_ended");
    }

    // 메모리를 세고 끝내는가.
    plan.limits = Limits {
        memory: 320 << 20,
        ..plan.limits
    };
    match run(&plan, &ws, "perl -e '$x = \"x\" x (96 << 20); sleep 5'") {
        Err(BoxError::Over(Over::Memory)) => Ok(()),
        _ => Err("no_limits"),
    }
}

fn run(plan: &Plan, ws: &Path, script: &str) -> Result<(i32, String), BoxError> {
    let mut r = start(plan, ws, script)?;
    let (out, err) = (r.child.stdout.take(), r.child.stderr.take());
    let mut text = String::new();
    std::thread::scope(|s| {
        s.spawn(|| err.map(|mut e| std::io::copy(&mut e, &mut std::io::sink())));
        out.map(|mut o| o.read_to_string(&mut text))
    });
    Ok((r.wait()?, text))
}
