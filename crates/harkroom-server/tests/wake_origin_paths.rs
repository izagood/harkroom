//! 깨움을 쓰는 길의 전수표(`core::wake_origin`) — DB 없이 소스·골든 문장·마이그레이션을 훑는다.
//! 새 길을 더하고 표를 안 고치면 여기서 실패한다: 깨움 행을 [`wake_write`] 밖에서 넣기, 표에 없는 inbox·예약 넣기, 표에 없는 사유·출처.
use harkroom_server::core::wake_origin::{REASONS, WakeOrigin};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files(&p, ext, out);
        } else if p.extension().is_some_and(|x| x == ext) {
            out.push(p);
        }
    }
}

/// 주석 줄을 빼고, 문자열 이음(`\` + 줄바꿈)과 공백·따옴표를 한 칸으로 줄인 소문자 글.
fn flat(text: &str, comment: &str) -> String {
    text.lines()
        .filter(|l| !l.trim_start().starts_with(comment))
        .collect::<Vec<_>>()
        .join("\n")
        .replace("\\\n", " ")
        .replace("\\n", " ")
        .replace(['"', '\\'], " ")
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// `verb table` 이 몇 번 나오나 — 표 이름 뒤가 이름 글자면(예: `wake_x`) 세지 않는다. `public.` 이 붙은 꼴도 센다.
fn count(flat: &str, verb: &str, table: &str) -> usize {
    ["", "public.", "only "]
        .iter()
        .map(|prefix| {
            let needle = format!("{verb} {prefix}{table}");
            flat.match_indices(&needle)
                .filter(|(i, _)| {
                    !flat[i + needle.len()..]
                        .starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                })
                .count()
        })
        .sum()
}

/// `src` 아래 파일 → 그 문장 수(0 은 뺀다). 이름은 `src/` 부터.
fn in_src(verb: &str, table: &str) -> BTreeMap<String, usize> {
    let mut paths = vec![];
    files(&root().join("src"), "rs", &mut paths);
    assert!(paths.len() > 100, "src walk looks broken");
    paths
        .iter()
        .filter_map(|p| {
            let n = count(
                &flat(&std::fs::read_to_string(p).unwrap(), "//"),
                verb,
                table,
            );
            let name = p.strip_prefix(root()).unwrap().to_string_lossy();
            (n > 0).then(|| (name.into_owned(), n))
        })
        .collect()
}

/// 골든 SQL 조각 가운데 그 문장이 든 열쇠.
fn in_golden(verb: &str, table: &str) -> BTreeSet<String> {
    let text = std::fs::read_to_string(root().join("golden/sql_fragments.json")).unwrap();
    let all: BTreeMap<String, serde_json::Value> = serde_json::from_str(&text).unwrap();
    all.iter()
        .filter(|(_, v)| count(&flat(&v.to_string(), "//"), verb, table) > 0)
        .map(|(k, _)| k.clone())
        .collect()
}

fn in_migrations(verb: &str, table: &str) -> BTreeSet<String> {
    let mut paths = vec![];
    files(&root().join("migrations"), "sql", &mut paths);
    paths
        .iter()
        .filter(|p| {
            count(
                &flat(&std::fs::read_to_string(p).unwrap(), "--"),
                verb,
                table,
            ) > 0
        })
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| (*n).to_owned()).collect()
}

fn table(rows: &[(&str, usize)]) -> BTreeMap<String, usize> {
    rows.iter().map(|(n, c)| ((*n).to_owned(), *c)).collect()
}

/// 깨움 행을 넣는 문장은 `core/wake_write.rs` 의 둘(같이 쓰기·단독 쓰기)뿐이다.
#[test]
fn only_wake_write_inserts_wake_rows() {
    const HELP: &str = "깨움 행은 core/wake_write.rs 의 함수로만 넣는다(출처를 필수로 받는다)";
    assert_eq!(
        in_src("insert into", "wake"),
        table(&[("src/core/wake_write.rs", 2)]),
        "{HELP}"
    );
    assert_eq!(in_golden("insert into", "wake"), set(&[]), "{HELP}");
    // 218 은 옮길 때 한 번 돈 문장이다(280 앞).
    assert_eq!(
        in_migrations("insert into", "wake"),
        set(&["218_agent_inbox_retire.sql"]),
        "{HELP}"
    );
    for verb in ["merge into", "copy"] {
        assert_eq!(in_src(verb, "wake"), table(&[]), "{HELP}");
    }
}

/// (파일, inbox 넣기 수, 예약 넣기 수, 그 파일이 정하는 출처)
type Row = (&'static str, usize, usize, &'static [WakeOrigin]);

/// 깨움을 낳는 넣기(inbox 줄·예약 행) 자리와 그 길의 출처. 새 자리가 생기면 출처를 정하고 여기에 더한다.
#[test]
fn every_path_that_leads_to_a_wake_is_listed() {
    use WakeOrigin::*;
    let src: &[Row] = &[
        (
            "src/core/ask_sync.rs",
            1,
            0,
            &[AskAnswered, AskClosed, AskStep],
        ),
        ("src/core/split_collect.rs", 1, 0, &[DelegationDone]),
        // 문장만 둔다 — 쓰는 곳은 `objective_stall.rs`.
        ("src/core/delegation_recall.rs", 1, 0, &[]),
        ("src/core/pr_watch_status.rs", 1, 0, &[PrWatch, PrWatchLead]),
        ("src/core/ui_check.rs", 1, 0, &[UiAction]),
        ("src/core/ui_action.rs", 1, 0, &[UiAction]),
        // 울리는 예약 — 출처는 `wake_origin::reservation` 이 줄의 표지로 가른다.
        ("src/loops/wake.rs", 1, 0, &[]),
        (
            "src/loops/delegation_deadline.rs",
            1,
            0,
            &[DelegationUpdate],
        ),
        // 예약을 거는 곳 — 줄 `meta` 의 표지가 `reservation` 의 갈래와 맞아야 한다.
        ("src/core/quota_wait.rs", 0, 1, &[]),
        ("src/core/objective_loop.rs", 0, 1, &[]),
        ("src/core/switch_trial.rs", 0, 1, &[]),
    ];
    let pick = |f: fn(&Row) -> usize| {
        table(
            &src.iter()
                .map(|r| (r.0, f(r)))
                .filter(|r| r.1 > 0)
                .collect::<Vec<_>>(),
        )
    };
    let not_tests = |m: BTreeMap<String, usize>| {
        // `mcp/turn_wake.rs` 는 골든 `wake_insert` 를 쓴다 — 파일 안 글자는 단위 시험의 대조뿐이다.
        m.into_iter()
            .filter(|(k, _)| k != "src/core/mcp/turn_wake.rs")
            .collect::<BTreeMap<_, _>>()
    };
    assert_eq!(in_src("insert into", "inbox"), pick(|r| r.1));
    assert_eq!(
        not_tests(in_src("insert into", "agent_wake")),
        pick(|r| r.2)
    );
    for (file, _, _, origins) in src {
        let text = std::fs::read_to_string(root().join(file)).unwrap();
        for o in *origins {
            assert!(
                text.contains(&format!("WakeOrigin::{o:?}")),
                "{file} no longer names {o:?}"
            );
        }
    }
    assert_eq!(
        in_golden("insert into", "inbox"),
        set(&[
            "delegate_inbox_insert",
            "mc_insert_inbox_many",
            "preempt_fire_inbox",
            "settled_inbox"
        ])
    );
    assert_eq!(
        in_golden("insert into", "agent_wake"),
        set(&["wake_insert"])
    );
    // SQL 함수가 넣는 회차 줄 — inbox 에만 넣고 깨움 행은 만들지 않는다.
    assert_eq!(
        in_migrations("insert into", "inbox"),
        set(&["233_bg_round.sql", "234_bg_round_cred.sql"])
    );
}

/// 글쓴이가 사람이어도 그 사람이 지금 쓴 글이 아닌 길은 제 출처를 직접 준다 — 빠지면 사람의 부름으로 적힌다.
#[test]
fn server_written_posts_name_their_origin() {
    for (file, origin) in [
        ("src/core/thread_plan_manager.rs", "PlanStart"),
        ("src/loops/scheduled.rs", "ScheduledPost"),
    ] {
        let text = flat(&std::fs::read_to_string(root().join(file)).unwrap(), "//");
        assert!(
            text.contains(&format!("wakeorigin::{}", origin.to_lowercase())),
            "{file} must give {origin}"
        );
    }
}

/// 권한용 일 칸을 다루는 파일 — 새 자리가 생기면 검증된 임대·예약에서 온 값인지 보고 여기에 더한다. 옛 `work_id` 를 옮겨 담지 않는다.
#[test]
fn only_listed_files_touch_the_work_column() {
    let mut paths = vec![];
    files(&root().join("src"), "rs", &mut paths);
    let touching: BTreeSet<String> = paths
        .iter()
        .filter(|p| flat(&std::fs::read_to_string(p).unwrap(), "//").contains("auth_work_id"))
        .map(|p| {
            p.strip_prefix(root())
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(
        touching,
        set(&[
            "src/core/mcp/turn_wake.rs",
            "src/core/turn_lease.rs",
            "src/core/wake_only.rs",
            "src/core/wake_origin.rs",
            "src/core/wake_write.rs",
        ])
    );
    let golden = std::fs::read_to_string(root().join("golden/sql_fragments.json")).unwrap();
    assert!(!golden.contains("auth_work_id"));
    assert_eq!(
        in_migrations("add column", "auth_work_id"),
        set(&["280_wake_origin.sql"])
    );
}

/// 마이그레이션 글에서 마지막으로 건 `name` 제약의 `in (…)` 목록.
fn last_list(name: &str) -> BTreeSet<String> {
    let mut paths = vec![];
    files(&root().join("migrations"), "sql", &mut paths);
    paths.sort();
    let mut found = None;
    for p in paths {
        let text = std::fs::read_to_string(p).unwrap();
        if let Some(i) = text.rfind(&format!("add constraint {name}")) {
            let rest = &text[i..];
            let open = rest.find(" in (").unwrap() + 5;
            let close = open + rest[open..].find(')').unwrap();
            found = Some(
                rest[open..close]
                    .split(',')
                    .map(|v| v.trim().trim_matches('\'').to_owned())
                    .collect(),
            );
        }
    }
    found.unwrap_or_else(|| panic!("no {name}"))
}

/// 사유 전수표 = `inbox_reason_check`, 출처 목록 = `wake_origin_known`, 그리고 모든 출처가 어느 사유엔가 걸려 있다.
#[test]
fn reasons_and_origins_match_the_database_lists() {
    let reasons: BTreeSet<String> = REASONS.iter().map(|(r, _)| (*r).to_owned()).collect();
    assert_eq!(reasons.len(), REASONS.len(), "duplicate reason");
    assert_eq!(reasons, last_list("inbox_reason_check"));

    let mut origins: BTreeSet<String> = WakeOrigin::ALL
        .iter()
        .map(|o| o.as_str().to_owned())
        .collect();
    assert_eq!(origins.len(), WakeOrigin::ALL.len(), "duplicate origin");
    assert!(!origins.contains("unrecorded"));
    let used: BTreeSet<String> = REASONS
        .iter()
        .flat_map(|(_, os)| os.iter().map(|o| o.as_str().to_owned()))
        .collect();
    assert_eq!(used, origins, "an origin without a reason");
    origins.insert("unrecorded".to_owned());
    assert_eq!(origins, last_list("wake_origin_known"));
}

/// 훑는 눈이 실제로 잡는지 — 줄이 갈리거나 스키마·따옴표가 붙어도 센다.
#[test]
fn the_scan_sees_disguised_inserts() {
    for s in [
        "sqlx::query(\"insert into wake (account_id) values ($1)\")",
        "\"INSERT INTO \\\n    wake (account_id) values ($1)\"",
        "\"insert into public.wake select 1\"",
        "r#\"insert into \"wake\" (a) values (1)\"#",
    ] {
        assert_eq!(count(&flat(s, "//"), "insert into", "wake"), 1, "{s}");
    }
    assert_eq!(
        count(
            &flat("\"insert into wake_x (a)\"", "//"),
            "insert into",
            "wake"
        ),
        0
    );
    assert_eq!(
        count(
            &flat("// insert into wake (a)", "//"),
            "insert into",
            "wake"
        ),
        0
    );
}
