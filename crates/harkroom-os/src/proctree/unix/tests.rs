use super::*;

#[test]
fn lstart_parses_like_date_parse() {
    assert_eq!(parse_lstart(""), None);
    assert_eq!(parse_lstart("Wed Nov 11 17:30"), None);
    assert_eq!(parse_lstart("Wed Foo 11 17:30:56 2026"), None);
    let a = parse_lstart("Wed Nov 11 17:30:56 2026").unwrap();
    let b = parse_lstart("Wed Nov 11 17:30:57 2026").unwrap();
    assert_eq!(b - a, 1);
    // node `Math.floor(Date.parse(t)/1000)` 를 TZ=Asia/Seoul 에서 잰 값과 같아야 한다(그 TZ 로 돌릴 때만 잰다).
    if std::env::var("TZ").as_deref() == Ok("Asia/Seoul") {
        assert_eq!(a, 1_794_385_856);
        assert_eq!(
            parse_lstart("Sun Nov  1 00:00:00 2026"),
            Some(1_793_458_800)
        );
    }
    // 한 자리 날짜도 받는다(`Nov  1` — 공백 둘).
    assert!(parse_lstart("Sun Nov  1 00:00:00 2026").is_some());
}

#[test]
fn proc_stat_start_time_survives_spaces_and_parens_in_comm() {
    // 실제 줄 모양(칸 22 = 시작 틱). comm 에 공백·괄호가 들어도 마지막 `)` 뒤부터 센다.
    let tail = "S 1 4242 4242 0 -1 4194304 100 0 0 0 5 3 0 0 20 0 1 0 987654 1000000 200 18446744073709551615 0 0";
    for comm in ["(runner)", "(my runner)", "(a) b)", "(x (y))"] {
        let line = format!("4242 {comm} {tail}");
        assert_eq!(parse_proc_stat_start_ticks(&line), Some(987_654), "{comm}");
    }
    assert_eq!(parse_proc_stat_start_ticks(""), None);
    assert_eq!(parse_proc_stat_start_ticks("4242 runner S 1"), None);
    assert_eq!(parse_proc_stat_start_ticks("4242 (runner) S 1 2"), None);
    // 시작 틱 자리가 숫자가 아니면 못 읽은 것이다.
    let bad = format!("4242 (r) {}", tail.replace("987654", "x"));
    assert_eq!(parse_proc_stat_start_ticks(&bad), None);

    let sys = "cpu  1 2 3\nintr 5\nctxt 9\nbtime 1794385000\nprocesses 77\n";
    assert_eq!(parse_proc_btime(sys), Some(1_794_385_000));
    assert_eq!(parse_proc_btime("cpu 1 2\nbtimex 5\n"), None);
    assert_eq!(parse_proc_btime("btime\n"), None);

    let line = format!("4242 (runner) {tail}");
    // 987654 틱 ÷ 100 = 9876초(초 아래 버림).
    assert_eq!(proc_start_sec(&line, sys, 100), Some(1_794_385_000 + 9876));
    // 1초 뒤에 뜬 프로세스는 다른 값이다 — pid 재사용을 가르는 축.
    let later = line.replace("987654", "987754");
    assert_eq!(proc_start_sec(&later, sys, 100), Some(1_794_385_000 + 9877));
    assert_eq!(proc_start_sec(&line, sys, 0), None);
    assert_eq!(proc_start_sec(&line, "cpu 1\n", 100), None);
}

/// security P2-5: SIGTERM 을 무시하는 자식(손자 포함) — 그룹 SIGKILL 뒤 그 그룹에 남은 프로세스가 없다.
#[test]
fn sigterm_ignoring_child_group_is_gone_after_group_sigkill() {
    use std::os::unix::process::CommandExt;
    let mut child = unsafe {
        std::process::Command::new("sh")
            .args(["-c", "trap '' TERM; sleep 60 & wait"])
            .pre_exec(|| {
                // forkpty 자식처럼 자기 그룹을 갖게 한다.
                libc::setpgid(0, 0);
                Ok(())
            })
            .spawn()
            .unwrap()
    };
    let pid = child.id();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let pgid = unsafe { libc::getpgid(pid as i32) };
    unsafe { libc::killpg(pgid, libc::SIGTERM) };
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(
        child.try_wait().unwrap().is_none(),
        "SIGTERM 을 무시하고 산다"
    );

    assert_eq!(kill_process_group(pid), KillGroup::Sent);
    let t = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() && t.elapsed() < std::time::Duration::from_secs(5) {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(child.try_wait().unwrap().is_some(), "자식이 죽었다");
    // 그룹 전체(손자 sleep 포함)가 없다.
    let mut gone = false;
    for _ in 0..100 {
        if unsafe { libc::killpg(pgid, 0) } != 0 {
            gone = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(gone, "그룹에 남은 프로세스가 없다");
}

/// security P2-2: 러너 자신의 그룹이면 보내지 않는다. pid 0·1 은 거른다.
#[test]
fn never_kills_own_group_or_invalid_pids() {
    assert_eq!(kill_process_group(std::process::id()), KillGroup::OwnGroup);
    assert_eq!(kill_process_group(0), KillGroup::Invalid);
    assert_eq!(kill_process_group(1), KillGroup::Invalid);
    assert_eq!(kill_process_group(u32::MAX), KillGroup::Invalid);
}
