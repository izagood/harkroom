use super::*;
use crate::adapter::AgentHarness;
use crate::turn_attempt::{TurnSecrets, scrub_after_run};
use serde_json::{Value, json};
use std::fs;

// 가짜 값 — 진짜와 같은 32자 base64url 꼴(`-`·`_` 포함).
fn fake(c: char) -> String {
    format!("{c}-{}_{c}", c.to_string().repeat(28))
}

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn dir(tag: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("hk-linksec-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    Dir(d)
}

/// 오퍼레이터 `write_runner_ledger` 가 쓰는 모양 그대로.
fn ledger(secrets: &[&str]) -> String {
    let runners: Vec<Value> = secrets
        .iter()
        .enumerate()
        .map(|(i, s)| {
            json!({"agentId": format!("a{i}"), "pid": 100 + i, "incarnationId": format!("i{i}"), "linkSecret": s,
                "startedAtMs": 5, "bootTimeSec": null, "spawnedByNonce": "nonce-kept", "spawnedByAppVersion": "0.0.1"})
        })
        .collect();
    json!({"version": 1, "runners": runners}).to_string()
}
fn put_ledger(root: &Path, sub: &str, secrets: &[&str]) {
    fs::create_dir_all(root.join(sub)).unwrap();
    fs::write(root.join(sub).join("runners-v1.json"), ledger(secrets)).unwrap();
}
fn tool_line(text: &str) -> String {
    json!({"type": "user", "message": {"content": [{"type": "tool_result", "content": text}]}})
        .to_string()
}

/// 완료 조건 1: 자기·다른 러너 값이 섞인 기록(이스케이프된 장부 출력·값만 뽑은 출력·곁 폴더)에서 전부 가려지고,
/// 턴 열쇠·받아 쓴 비밀도 그대로 가려지며, 나머지 내용과 jsonl 모양은 한 글자도 안 바뀐다.
#[test]
fn own_and_other_runner_secrets_are_masked_and_jsonl_survives() {
    let t = dir("mix");
    let root = t.0.join("c").join("aaaa1111");
    let (own, other, neighbor) = (fake('A'), fake('B'), fake('C'));
    put_ledger(&root, "operator", &[&own, &other]);
    put_ledger(&t.0.join("c").join("bbbb2222"), "operator", &[&neighbor]);
    let lease = root.join("turn-secrets").join("l1");
    fs::create_dir_all(&lease).unwrap();
    let mounted = format!("mounted-{}", "m".repeat(24));
    fs::write(lease.join("s1"), &mounted).unwrap();
    let key = format!("turnkey-{}", "k".repeat(24));

    let printed = ledger(&[&own, &other]);
    let nested = json!({"stdout": printed}).to_string();
    let lines = [
        tool_line(&printed),
        tool_line(&nested),
        tool_line(&format!("{own}\n{other}\n{neighbor}\n")),
        tool_line(&format!("{key} {mounted} 한글 \u{1f600} keep")),
        json!({"type": "assistant", "text": "그대로 남는 줄"}).to_string(),
    ];
    let before = format!("{}\n", lines.join("\n"));
    let rec = t.0.join("sid.jsonl");
    fs::write(&rec, &before).unwrap();
    let side = t.0.join("sid").join("tool-results");
    fs::create_dir_all(&side).unwrap();
    fs::write(side.join("o.txt"), &printed).unwrap();

    let link = LinkSecrets::read(&own, Some(&root.join("turn-secrets")));
    let s = TurnSecrets::build(&own, &[&key], Some(&lease)).with_link(&link);
    let tally = scrub_after_run("k", AgentHarness::ClaudeCode, Some(&rec), Some("sid"), &s);
    assert_eq!(tally.failed, 0);

    let mut want = before;
    for v in [&own, &other, &neighbor, &key, &mounted] {
        want = want.replace(v.as_str(), "***");
    }
    let got = fs::read_to_string(&rec).unwrap();
    assert_eq!(got, want);
    for l in got.lines() {
        serde_json::from_str::<Value>(l).unwrap();
    }
    assert_eq!(
        fs::read_to_string(side.join("o.txt")).unwrap(),
        ledger(&["***", "***"])
    );
}

/// 턴 시작에만·끝에만 장부에 있던 러너도 값만 뽑은 출력에서 가려진다. 개명 전(`daemon/`) 장부도 본다.
#[test]
fn runners_seen_only_at_start_or_end_are_covered() {
    let t = dir("span");
    let (gone, late, legacy) = (fake('D'), fake('E'), fake('F'));
    put_ledger(&t.0, "operator", &[&gone]);
    put_ledger(&t.0, "daemon", &[&legacy]);
    let link = LinkSecrets::read("", Some(&t.0.join("turn-secrets")));
    put_ledger(&t.0, "operator", &[&late]);
    let n = link.needles();
    for v in [&gone, &late, &legacy] {
        assert!(n.contains(v));
    }
}

/// 턴 도중에만 살았던 러너 — 어느 장부에도 없지만 이름표가 있으면 가려진다. 이름표가 없어도 같은 값이면 함께 가려진다.
#[test]
fn labeled_values_are_masked_without_any_ledger() {
    let t = dir("label");
    let (v, w) = (fake('G'), fake('H'));
    let rec = t.0.join("s.jsonl");
    let body = [
        tool_line(&json!({"a": ledger(&[&v])}).to_string()),
        tool_line(&format!("HARKROOM_RUNNER_SECRET={w} other")),
        tool_line(&format!("bare {v}")),
    ]
    .join("\n");
    fs::write(&rec, body).unwrap();
    let s = TurnSecrets::build("", &[], None);
    let tally = scrub_after_run("k", AgentHarness::Codex, Some(&rec), None, &s);
    assert_eq!(tally.replaced, 3);
    let got = fs::read_to_string(&rec).unwrap();
    assert!(!got.contains(&v) && !got.contains(&w));
    for l in got.lines() {
        serde_json::from_str::<Value>(l).unwrap();
    }
}

/// 코드·설명 글의 `linkSecret` 은 값이 아니다.
#[test]
fn code_mentions_are_not_values() {
    let mut out = BTreeSet::new();
    for s in [
        "linkSecret: entry.linkSecretValue, linkSecret = shortName",
        "linkSecret",
        "linkSecret은 abcdefghijklmnopqrstuvwxyz012345",
        r#"{"linkSecret":null}"#,
        r#"{"linkSecret":"***"}"#,
        &format!("linkSecret: {}", "x".repeat(33)),
    ] {
        labeled_values(s.as_bytes(), s.len(), &mut out);
    }
    assert!(out.is_empty(), "{}개", out.len());
}

/// 깨진 장부·없는 뿌리는 턴을 막지 않는다. `Debug` 에는 값이 없다.
#[test]
fn broken_ledger_is_skipped_and_debug_hides_values() {
    let t = dir("broken");
    fs::create_dir_all(t.0.join("operator")).unwrap();
    fs::write(t.0.join("operator").join("runners-v1.json"), "{oops").unwrap();
    let own = fake('J');
    let link = LinkSecrets::read(&own, Some(&t.0.join("turn-secrets")));
    assert!(link.needles().contains(&own));
    assert!(!format!("{link:?}").contains(&own));
    assert!(LinkSecrets::read("", None).needles().is_empty());
}
