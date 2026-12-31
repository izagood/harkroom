//! `box-run <표 번호>` — 하네스의 셸에서 돈다. 번호를 도우미에게 주고, 돌아오는 출력을 그대로 흘린다.
//!
//! 연결이 끊기면 도우미가 상자를 죽인다. 그래서 하네스가 이 프로세스를 끝내면 명령도 끝난다.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

/// 도우미의 소켓. 러너가 하네스에 준다.
pub const SOCKET_ENV: &str = "HARKROOM_BOX_SOCKET";
/// 상자가 명령을 돌리지 못했을 때의 종료 코드.
pub const FAILED: i32 = 126;

fn fail(why: &str) -> i32 {
    eprintln!("harkroom: 명령을 돌리지 않았습니다 ({why})");
    FAILED
}

pub fn main(args: &[String], socket: Option<&str>) -> i32 {
    let [no] = args else {
        return fail("usage: box-run <ticket>");
    };
    if !super::tickets::is_ticket_no(no) {
        return fail("bad_ticket");
    }
    let Some(socket) = socket.filter(|s| !s.is_empty()) else {
        return fail("no_box");
    };
    run(
        no,
        Path::new(socket),
        &mut std::io::stdout(),
        &mut std::io::stderr(),
    )
}

pub fn run<'a>(no: &str, socket: &Path, out: &'a mut dyn Write, err: &'a mut dyn Write) -> i32 {
    let Ok(mut s) = UnixStream::connect(socket) else {
        return fail("no_box");
    };
    if writeln!(s, "{}", json!({ "ticket": no })).is_err() {
        return fail("no_box");
    }
    for line in BufReader::new(s).lines() {
        let Some(v) = line
            .ok()
            .and_then(|l| serde_json::from_str::<Value>(&l).ok())
        else {
            break;
        };
        for (key, to) in [("out", &mut *out), ("err", &mut *err)] {
            if let Some(b) = v[key].as_str().and_then(|b| STANDARD.decode(b).ok())
                && to.write_all(&b).and_then(|()| to.flush()).is_err()
            {
                return FAILED;
            }
        }
        if let Some(why) = v["refused"].as_str() {
            return fail(why);
        }
        if let Some(code) = v["exit"].as_i64() {
            return code as i32;
        }
    }
    fail("box_gone")
}
