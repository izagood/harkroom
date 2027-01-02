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
/// 상한을 넘어 명령을 끝냈거나, 끝까지 돌았는지 모를 때의 종료 코드.
pub const ENDED: i32 = 137;

fn fail(why: &str) -> i32 {
    let (text, code) = explain(why);
    eprintln!("{text}");
    code
}

/// 명령이 돌다가 끝났는지(또는 돌았는지 모르는지), 아예 돌지 않았는지를 가려 적는다.
fn explain(why: &str) -> (String, i32) {
    let ended = match why {
        "over_memory" => {
            "샌드박스의 메모리 상한을 넘어 명령을 끝냈습니다. 임시 폴더에 쓴 것도 셉니다"
        }
        "over_tasks" => "샌드박스의 프로세스 수 상한(스레드 포함)을 넘어 명령을 끝냈습니다",
        "over_sent" => "이 턴이 인터넷으로 보낼 수 있는 양을 넘어 명령을 끝냈습니다",
        // 명령이 돈 뒤에도 나온다.
        "box_gone" | "box_io" => {
            "샌드박스와 끊겨 명령이 끝까지 돌았는지 모릅니다. 일부 돌았을 수 있으니, 다시 돌리기 전에 결과를 먼저 확인하세요"
        }
        "machine_memory" => "이 기기의 메모리가 모자라 명령을 끝냈습니다. 잠시 뒤 다시 돌려 주세요",
        _ => "",
    };
    if !ended.is_empty() {
        return (format!("harkroom: {ended} ({why})"), ENDED);
    }
    let hint = match why {
        "low_memory" => ". 이 기기에 남은 메모리가 적습니다. 잠시 뒤 다시 돌려 주세요",
        "too_many" => {
            ". 한 턴에서 동시에 도는 명령이 너무 많습니다. 앞 명령이 끝난 뒤 다시 돌려 주세요"
        }
        "bad_ticket" => {
            ". 명령마다 번호를 한 번만 씁니다. 이 줄을 다시 돌리지 말고 원래 명령을 새로 부르세요"
        }
        "stopping" => ". 턴이 끝나는 중입니다",
        _ => {
            ". 샌드박스가 뜨지 않았고, 명령을 바꿔도 풀리지 않습니다. 되풀이하지 말고 이 글을 스레드에 적으세요"
        }
    };
    (
        format!("harkroom: 명령을 돌리지 않았습니다{hint} ({why})"),
        FAILED,
    )
}

#[cfg(test)]
#[test]
fn a_command_that_was_ended_is_told_apart_from_one_that_never_ran() {
    for why in ["over_memory", "over_tasks", "over_sent", "machine_memory"] {
        let (text, code) = explain(why);
        assert!(text.contains("끝냈습니다") && text.contains(why), "{text}");
        assert_eq!(code, ENDED);
    }
    for why in ["box_gone", "box_io"] {
        let (text, code) = explain(why);
        assert!(
            text.contains("일부 돌았을 수") && text.contains(why),
            "{text}"
        );
        assert!(!text.contains("돌리지 않았습니다"), "{text}");
        assert_eq!(code, ENDED);
    }
    for why in ["low_memory", "too_many", "bad_ticket", "no_box"] {
        let (text, code) = explain(why);
        assert!(text.contains("돌리지 않았습니다") && text.contains(why));
        assert_eq!(code, FAILED);
    }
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
