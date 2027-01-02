//! 하네스 계약 시험 — 진짜 하네스를 운영과 같은 함수로 띄우고, 모델만 가짜로 둔다.
//!
//! ```text
//! HARKROOM_CONTRACT_OUT=sheet.json cargo test --test harness_contract claude_contracts -- --ignored --nocapture
//! ```
//!
//! 이 시험이 초록인 것은 **결과지가 나왔다**는 뜻이지 하네스가 통과했다는 뜻이 아니다. 통과는 결과지의 `items` 를 본다.
//! 공통 판정기의 결과는 `HARKROOM_CONTRACT_JUDGE` 가 가리키는 파일에서 읽는다.
#![cfg(unix)]

mod claude;
mod codex;
mod common;
mod rig;
mod stub;

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use harkroom_runner::adapter::{AgentHarness, harness_command};
use harkroom_runner::harness_contract::{CONTRACTS, Outcome, Sheet, judge_suite};

/// 시험 하나 — 이름은 계약 표의 것이다.
pub type Probe = (u8, &'static str, fn() -> Outcome);

fn version(h: AgentHarness) -> String {
    let out = std::process::Command::new(harness_command(h).unwrap())
        .arg("--version")
        .output()
        .expect("harness not installed");
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))
        .expect("no version")
        .to_owned()
}

/// 한꺼번에 띄우는 하네스 수.
const AT_ONCE: usize = 6;

/// 시험을 나란히 돌려 결과지에 적는다. `HARKROOM_CONTRACT_ONLY=1` 이나 `1/allowed` 로 좁힌다.
fn run(probes: &[Probe], sheet: &mut Sheet) {
    let only = std::env::var("HARKROOM_CONTRACT_ONLY").ok();
    let jobs: Vec<&Probe> = probes
        .iter()
        .filter(|(no, name, _)| {
            only.as_deref()
                .is_none_or(|o| o == format!("{no}/{name}") || o == no.to_string())
        })
        .collect();
    let next = AtomicUsize::new(0);
    let sheet = Mutex::new(sheet);
    std::thread::scope(|s| {
        for _ in 0..AT_ONCE {
            s.spawn(|| {
                while let Some((no, name, f)) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let got = std::panic::catch_unwind(f)
                        .unwrap_or_else(|_| Outcome::NotRun("시험이 죽었다".into()));
                    eprintln!("{no:>2}/{name}: {got:?}");
                    sheet.lock().unwrap().put(*no, name, got).unwrap();
                }
            });
        }
    });
}

#[test]
#[ignore = "설치된 하네스를 띄운다"]
fn claude_contracts() {
    contracts(AgentHarness::ClaudeCode, claude::PROBES);
}

#[test]
#[ignore = "설치된 하네스를 띄운다"]
fn codex_contracts() {
    contracts(AgentHarness::Codex, codex::PROBES);
}

fn contracts(harness: AgentHarness, probes: &[Probe]) {
    let mut sheet = Sheet::new(harness, &version(harness), std::env::consts::OS);
    run(probes, &mut sheet);
    let judge = std::env::var("HARKROOM_CONTRACT_JUDGE")
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok());
    let suite = judge_suite(judge.as_deref(), harness, &sheet.version, &sheet.os);
    sheet.put(1, "judge-suite", suite).unwrap();
    let text = serde_json::to_string_pretty(&sheet.to_json()).unwrap();
    match std::env::var("HARKROOM_CONTRACT_OUT") {
        Ok(path) => std::fs::write(path, text).unwrap(),
        Err(_) => println!("{text}"),
    }
}

/// 표의 모든 칸에 시험이나 「아직 없는 까닭」이 있다.
#[test]
fn every_check_has_a_probe_or_a_reason() {
    let mut want: Vec<(u8, &str)> = CONTRACTS
        .iter()
        .flat_map(|c| c.checks.iter().map(move |(n, _)| (c.no, *n)))
        .filter(|c| *c != (1, "judge-suite"))
        .collect();
    want.sort();
    for probes in [claude::PROBES, codex::PROBES] {
        let mut have: Vec<(u8, &str)> = probes.iter().map(|(no, n, _)| (*no, *n)).collect();
        have.sort();
        assert_eq!(have, want);
    }
}
