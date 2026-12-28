use super::*;
#[cfg(unix)]
use std::os::unix::fs::symlink;

// 토큰 모양 리터럴은 조립한다(gitleaks).
fn value() -> String {
    format!("ghp_{}", "d".repeat(36))
}
fn multi() -> String {
    [
        "-----BEGIN TEST KEY-----".to_string(),
        "S".repeat(40),
        "T".repeat(40),
        "-----END TEST KEY-----".to_string(),
    ]
    .join("\n")
}
fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "hk-scrub-{tag}-{}-{}",
        std::process::id(),
        TMP_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn plain_json_url_base64_masked_and_short_ignored() {
    let v = value();
    let needles = scrub_needles(v.as_bytes());
    let line = serde_json::json!({
        "a": format!("x {v} y"),
        "b": STANDARD.encode(v.as_bytes()),
        "c": encode_uri_component(&format!("{v}!")),
    })
    .to_string();
    let (text, replaced) = scrub_text(&line, &needles);
    assert_eq!(replaced, 3);
    assert!(!text.contains(&v));
    let parsed: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(parsed["a"], "x *** y");
    assert!(scrub_needles(b"short").is_empty());
}

#[test]
fn multiline_value_masks_escaped_whole_and_lines_jsonl_stays_json() {
    let m = multi();
    let needles = scrub_needles(m.as_bytes());
    let jsonl = [
        serde_json::json!({"type": "tool_result", "content": format!("cat k.pem\n{m}\n")}).to_string(),
        serde_json::json!({"type": "assistant", "text": format!("the second line is {}", "S".repeat(40))})
            .to_string(),
    ]
    .join("\n");
    let (text, _) = scrub_text(&jsonl, &needles);
    assert!(!text.contains(&"S".repeat(40)));
    assert!(!text.contains(&"T".repeat(40)));
    for l in text.split('\n') {
        serde_json::from_str::<serde_json::Value>(l).unwrap();
    }
}

#[test]
fn encode_uri_component_matches_js() {
    assert_eq!(encode_uri_component("a b/c?d=e&f"), "a%20b%2Fc%3Fd%3De%26f");
    assert_eq!(encode_uri_component("-_.!~*'()"), "-_.!~*'()");
    assert_eq!(encode_uri_component("가"), "%EA%B0%80");
}

#[cfg(unix)]
#[test]
fn file_rewritten_keeping_mode_symlink_untouched() {
    let v = value();
    let dir = tmpdir("file");
    let f = dir.join("s.jsonl");
    fs::write(&f, format!("{}\n", serde_json::json!({"t": v}))).unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(scrub_file(&f, &scrub_needles(v.as_bytes())).unwrap(), 1);
    assert_eq!(fs::read_to_string(&f).unwrap(), "{\"t\":\"***\"}\n");
    assert_eq!(
        fs::metadata(&f).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let target = dir.join("target.txt");
    fs::write(&target, &v).unwrap();
    symlink(&target, dir.join("link.jsonl")).unwrap();
    assert_eq!(
        scrub_file(&dir.join("link.jsonl"), &scrub_needles(v.as_bytes())).unwrap(),
        0
    );
    assert_eq!(fs::read_to_string(&target).unwrap(), v);
    assert_eq!(
        scrub_file(&dir.join("missing.jsonl"), &scrub_needles(v.as_bytes())).unwrap(),
        0
    );
    // 임시 파일이 남지 않는다.
    let left: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name())
        .collect();
    assert!(
        left.iter()
            .all(|n| !n.to_string_lossy().ends_with(".scrub")),
        "{left:?}"
    );
}

#[test]
fn non_utf8_file_still_masked_other_bytes_kept() {
    let v = value();
    let dir = tmpdir("bin");
    let f = dir.join("mixed.jsonl");
    let mut data = vec![0xff, 0xfe, b'\n'];
    data.extend_from_slice(v.as_bytes());
    data.push(0x80);
    fs::write(&f, &data).unwrap();
    assert_eq!(scrub_file(&f, &scrub_needles(v.as_bytes())).unwrap(), 1);
    assert_eq!(
        fs::read(&f).unwrap(),
        [&[0xff, 0xfe, b'\n'][..], b"***", &[0x80]].concat()
    );
}

#[cfg(unix)]
#[test]
fn t1_session_dir_tool_results_and_subagents_masked_symlinks_and_depth_skipped() {
    let v = value();
    let root = tmpdir("sess");
    let sess = root.join("11111111-2222-4333-8444-555555555555");
    fs::create_dir_all(sess.join("tool-results")).unwrap();
    fs::create_dir_all(sess.join("subagents")).unwrap();
    let tool = sess.join("tool-results").join("toolu_01.txt");
    let sub = sess.join("subagents").join("agent-1.jsonl");
    fs::write(&tool, format!("long output\n{v}\nmore")).unwrap();
    fs::write(&sub, format!("{}\n", serde_json::json!({"text": v}))).unwrap();
    let outside = root.join("outside.txt");
    fs::write(&outside, &v).unwrap();
    symlink(&outside, sess.join("tool-results").join("link.txt")).unwrap();
    symlink(&root, sess.join("loop")).unwrap();
    let mut deep = sess.clone();
    for i in 0..SCRUB_MAX_DEPTH {
        deep = deep.join(format!("d{i}"));
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("too-deep.txt"), &v).unwrap();
    let mut skipped = Vec::new();
    let n = scrub_path(
        &sess,
        &scrub_needles(v.as_bytes()),
        &mut |p| skipped.push(p.to_path_buf()),
        &mut |_, _| {},
    );
    assert_eq!(
        n,
        ScrubTally {
            replaced: 2,
            failed: 0
        }
    );
    assert_eq!(fs::read_to_string(&tool).unwrap(), "long output\n***\nmore");
    assert!(!fs::read_to_string(&sub).unwrap().contains(&v));
    assert_eq!(fs::read_to_string(&outside).unwrap(), v);
    assert_eq!(fs::read_to_string(deep.join("too-deep.txt")).unwrap(), v);
    assert!(skipped.is_empty());
    assert_eq!(
        scrub_path(
            &root.join("nope"),
            &scrub_needles(v.as_bytes()),
            &mut |_| {},
            &mut |_, _| {}
        ),
        ScrubTally::default()
    );
}

#[test]
fn oversized_file_skipped_with_path_reported() {
    let v = value();
    let dir = tmpdir("big");
    let big = dir.join("big.txt");
    let f = fs::File::create(&big).unwrap();
    f.set_len(SCRUB_MAX_STREAM_BYTES + 1).unwrap(); // 희소 파일
    let mut skipped = Vec::new();
    assert_eq!(
        scrub_path(
            &dir,
            &scrub_needles(v.as_bytes()),
            &mut |p| skipped.push(p.to_path_buf()),
            &mut |_, _| {}
        ),
        ScrubTally::default()
    );
    assert_eq!(skipped, vec![big]);
}

#[test]
fn turn_keys_scrubbed_across_paths_and_empty_needles_noop() {
    let bridge = format!("hkt_bridge_{}", "b".repeat(30));
    let shell = format!("hkt_shell_{}", "s".repeat(30));
    let needles = turn_key_needles(&[&bridge, &shell]);
    let dir = tmpdir("keys");
    let a = dir.join("a.jsonl");
    let b = dir.join("sess");
    fs::create_dir_all(&b).unwrap();
    fs::write(&a, format!("{bridge} {shell}")).unwrap();
    fs::write(b.join("t.txt"), &shell).unwrap();
    assert_eq!(
        scrub_turn_keys("k", &[a.clone(), b.clone(), dir.join("missing")], &needles),
        ScrubTally {
            replaced: 3,
            failed: 0
        }
    );
    assert_eq!(fs::read_to_string(&a).unwrap(), "*** ***");
    assert_eq!(scrub_turn_keys("k", &[a], &[]), ScrubTally::default());
}

#[test]
fn needles_longest_first() {
    let n = scrub_needles(value().as_bytes());
    assert!(n.windows(2).all(|w| w[0].len() >= w[1].len()));
}

#[cfg(unix)]
/// #2010 security 낮음: 디렉터리를 돌다 가운데 파일이 실패해도 멈추지 않고 뒤 파일을 가린다. 실패는 경로로 알리고 센다.
#[test]
fn middle_failure_does_not_stop_later_files() {
    // root 는 권한 검사를 건너뛰어 실패를 만들 수 없다.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let v = value();
    let dir = tmpdir("midfail");
    let a = dir.join("a.txt");
    let locked = dir.join("b");
    let c = dir.join("c.txt");
    fs::write(&a, &v).unwrap();
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("in.txt"), &v).unwrap();
    // 읽기는 되지만 임시 파일을 만들 수 없는 디렉터리 → 그 안 파일만 실패한다.
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    fs::write(&c, &v).unwrap();
    let mut errs = Vec::new();
    let t = scrub_path(
        &dir,
        &scrub_needles(v.as_bytes()),
        &mut |_| {},
        &mut |p, _| errs.push(p.to_path_buf()),
    );
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        t,
        ScrubTally {
            replaced: 2,
            failed: 1
        }
    );
    assert_eq!(errs, vec![locked.join("in.txt")]);
    assert_eq!(fs::read_to_string(&a).unwrap(), "***");
    assert_eq!(fs::read_to_string(&c).unwrap(), "***", "뒤 파일도 가린다");
    assert_eq!(fs::read_to_string(locked.join("in.txt")).unwrap(), v);
    // scrub_turn_keys 도 실패 수를 돌려준다.
    fs::write(&a, &v).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let t = scrub_turn_keys(
        "k",
        std::slice::from_ref(&dir),
        &scrub_needles(v.as_bytes()),
    );
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        t,
        ScrubTally {
            replaced: 1,
            failed: 1
        }
    );
}

/// 64MB 를 넘는 기록도 조각 경계에 걸친 값까지 제자리에서 가린다 — 크기와 나머지 바이트는 그대로다.
#[test]
fn oversized_record_is_masked_in_place() {
    let v = value();
    let needles = scrub_needles(v.as_bytes());
    let dir = tmpdir("big");
    let f = dir.join("big.jsonl");
    let mut body = vec![b'x'; usize::try_from(SCRUB_MAX_FILE_BYTES).unwrap() + 100];
    let label = format!("\"linkSecret\":\"{}\"", "Q".repeat(32));
    // 조각 경계(4MiB 와 그 근처)를 촘촘히 지난다.
    let mut at = 4 * 1024 * 1024 - 3 * (v.len() + label.len());
    for _ in 0..6 {
        body[at..at + v.len()].copy_from_slice(v.as_bytes());
        at += v.len() + 1;
        body[at..at + label.len()].copy_from_slice(label.as_bytes());
        at += label.len() + 1;
    }
    let end = body.len() - v.len();
    body[end..].copy_from_slice(v.as_bytes());
    fs::write(&f, &body).unwrap();
    let labeled = crate::link_secrets::labeled_needles(std::slice::from_ref(&f));
    assert!(labeled.contains(&"Q".repeat(32)));
    let all = merge_needles([needles, labeled]);
    let t = scrub_path(&f, &all, &mut |_| panic!("건너뛰었다"), &mut |_, _| {});
    assert_eq!((t.replaced, t.failed), (13, 0));
    let mut want = body;
    mask_bytes(&mut want, &all);
    assert!(fs::read(&f).unwrap() == want);
    assert!(!contains_any(&f, &all).unwrap());
}

/// 따옴표가 든 값이 JSON 속 JSON 에 적혀도 가려진다.
#[test]
fn nested_json_escapes_are_masked() {
    let v = "fake \"quoted\" value-0123456789";
    let one = serde_json::json!({"o": v}).to_string();
    let two = serde_json::json!({"o": one}).to_string();
    let three = serde_json::json!({"o": two}).to_string();
    for text in [one, two, three] {
        let (got, n) = scrub_text(&text, &scrub_needles(v.as_bytes()));
        assert_eq!(n, 1);
        assert!(!got.contains("quoted"));
    }
}

/// 바늘끼리 겹쳐도(여러 줄 비밀의 한 줄) 조각 경계 어디에 걸리든 긴 값이 통째로 가려진다.
#[test]
fn overlapping_needles_across_chunks_are_masked_whole() {
    let short = "short-line-0123456789";
    let long = format!("head-part-{short}-tail");
    let needles = vec![long.clone(), short.to_string()];
    let dir = tmpdir("overlap");
    let f = dir.join("a.log");
    let mut left = Vec::new();
    for back in 0..=2 * long.len() {
        let at = CHUNK_BYTES - back;
        let mut body = vec![b'x'; CHUNK_BYTES + 200];
        body[at..at + long.len()].copy_from_slice(long.as_bytes());
        fs::write(&f, &body).unwrap();
        assert_eq!(mask_file_in_place(&f, &needles).unwrap(), 1);
        body[at..at + long.len()].fill(b'*');
        if fs::read(&f).unwrap() != body {
            left.push(back);
        }
    }
    assert!(left.is_empty(), "남은 자리: {left:?}");
}

/// 제자리 덮기는 링크를 따라가지 않고, 쓸 수 없는 파일은 가릴 것이 있을 때만 실패다.
#[cfg(unix)]
#[test]
fn in_place_mask_refuses_links_and_reports_unwritable_files() {
    let dir = tmpdir("in-place");
    let needles = vec![value()];
    let (real, link) = (dir.join("real"), dir.join("link"));
    fs::write(&real, value()).unwrap();
    std::os::unix::fs::symlink(&real, &link).unwrap();
    assert!(open_in_place(&link, true).is_err() && open_in_place(&dir, false).is_err());
    assert_eq!(mask_file_in_place(&link, &needles).unwrap(), 0);
    assert_eq!(fs::read_to_string(&real).unwrap(), value());

    let clean = dir.join("clean");
    fs::write(&clean, "nothing here").unwrap();
    for p in [&real, &clean] {
        fs::set_permissions(p, fs::Permissions::from_mode(0o400)).unwrap();
    }
    assert_eq!(mask_file_in_place(&clean, &needles).unwrap(), 0);
    // root 는 mode 와 상관없이 쓴다.
    if unsafe { libc::geteuid() } != 0 {
        let e = mask_file_in_place(&real, &needles).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    }
}
