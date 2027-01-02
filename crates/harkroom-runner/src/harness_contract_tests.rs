use super::*;

const H: AgentHarness = AgentHarness::ClaudeCode;

fn full() -> Sheet {
    let mut s = Sheet::new(H, "2.1.300", "macos");
    for c in &CONTRACTS {
        for (name, _) in c.checks {
            s.put(c.no, name, Outcome::Pass).unwrap();
        }
    }
    s
}

#[test]
fn twelve_contracts_numbered_in_order_with_distinct_checks() {
    for (i, c) in CONTRACTS.iter().enumerate() {
        assert_eq!(usize::from(c.no), i + 1);
        let mut names: Vec<_> = c.checks.iter().map(|(n, _)| n).collect();
        assert!(!names.is_empty());
        names.sort();
        names.dedup();
        assert_eq!(names.len(), c.checks.len(), "{}", c.no);
    }
}

#[test]
fn an_empty_sheet_passes_nothing_and_a_full_one_passes_all() {
    let empty = Sheet::new(H, "2.1.300", "macos");
    for item in Item::ALL {
        assert!(!empty.passed(item));
        assert!(full().passed(item));
    }
}

/// 어느 칸이든 하나가 빠지거나 실패하면, 그 계약이 막는 항목만 닫힌다.
#[test]
fn one_bad_check_closes_exactly_the_items_of_its_contract() {
    for c in &CONTRACTS {
        for (name, _) in c.checks {
            for bad in [Outcome::Fail("x".into()), Outcome::NotRun("x".into())] {
                let mut s = full();
                s.results.insert((c.no, name.to_string()), bad);
                for item in Item::ALL {
                    assert_eq!(s.passed(item), !c.closes.contains(&item), "{}/{name}", c.no);
                }
            }
        }
    }
}

#[test]
fn a_failure_is_not_overwritten_and_unknown_checks_are_refused() {
    let mut s = Sheet::new(H, "2.1.300", "macos");
    s.put(1, "allowed", Outcome::Fail("no".into())).unwrap();
    s.put(1, "allowed", Outcome::Pass).unwrap();
    assert_eq!(s.get(1, "allowed"), Outcome::Fail("no".into()));
    assert!(s.put(1, "nope", Outcome::Pass).is_err());
    assert!(s.put(13, "allowed", Outcome::Pass).is_err());
}

#[test]
fn the_judge_result_counts_only_for_the_same_harness_version_and_os() {
    let of = |t: Option<&str>| judge_suite(t, H, "2.1.300", "macos");
    let ok = r#"{"harness":"claude-code","version":"2.1.300","os":"macos","passed":3,"failed":0}"#;
    assert_eq!(of(Some(ok)), Outcome::Pass);
    for bad in [
        ok.replace("2.1.300", "2.1.301"),
        ok.replace("macos", "linux"),
        ok.replace("claude-code", "codex"),
        ok.replace(r#""passed":3"#, r#""passed":0"#),
        ok.replace(r#","failed":0"#, ""),
        "{".into(),
    ] {
        assert!(matches!(of(Some(&bad)), Outcome::NotRun(_)), "{bad}");
    }
    assert!(matches!(of(None), Outcome::NotRun(_)));
    let failed = ok.replace(r#""failed":0"#, r#""failed":2"#);
    assert!(matches!(of(Some(&failed)), Outcome::Fail(_)));
}

#[test]
fn the_report_carries_every_check() {
    let v = Sheet::new(H, "2.1.300", "macos").to_json();
    assert_eq!(v["contracts"].as_array().unwrap().len(), 12);
    assert_eq!(v["items"]["bridge"], false);
    assert_eq!(v["contracts"][0]["checks"][0]["result"], "not_run");
}
