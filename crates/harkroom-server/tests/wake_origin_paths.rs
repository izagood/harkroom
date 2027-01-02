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
        // 기기가 켜져 시작하는 부름 — 출처는 `wake_origin::waited` 가 정한다.
        ("src/core/device_wait.rs", 1, 0, &[]),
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
                // 출처를 직접 적거나, 그 출처를 정하는 `wake_origin` 의 함수를 부른다.
                text.contains(&format!("WakeOrigin::{o:?}"))
                    || (*o == DelegationUpdate && text.contains("wake_origin::delegation_news("))
                    || (*o == PrWatch && text.contains("wake_origin::watch_stamps("))
                    || (*o == PrWatchLead && text.contains("wake_origin::watch_lead(")),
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

/// 시험 모듈을 뺀 소스 — 파일 끝의 `#[cfg(test)] mod …` 앞까지.
fn without_tests(text: &str) -> &str {
    text.find("#[cfg(test)]\nmod ").map_or(text, |i| &text[..i])
}

fn src_flat() -> BTreeMap<String, String> {
    let mut paths = vec![];
    files(&root().join("src"), "rs", &mut paths);
    paths
        .iter()
        .map(|p| {
            let text = std::fs::read_to_string(p).unwrap();
            let name = p.strip_prefix(root()).unwrap().to_string_lossy();
            (name.into_owned(), flat(without_tests(&text), "//"))
        })
        .collect()
}

/// `flat` 글 안에서 일 칸을 **쓰는** 자리 — (고치기 `set … auth_work_id =`, 넣기의 칸 목록).
/// 읽기는 별칭을 붙여(`w.auth_work_id`) 적으므로 갈린다. 별칭 없는 견줌도 고치기로 센다 — 놓치는 것보다 더 세는 쪽이다.
fn work_writes(flat: &str) -> (usize, usize) {
    let (mut set, mut listed) = (0, 0);
    for (i, _) in flat.match_indices("auth_work_id") {
        let before = &flat[..i];
        let after = flat[i + "auth_work_id".len()..].trim_start();
        if before.ends_with('.') {
            continue;
        }
        if after.starts_with('=') {
            set += 1;
        } else if after.starts_with([',', ')']) {
            listed += 1;
        }
    }
    (set, listed)
}

/// (파일, 그 글자가 나오는 수, 고치기, 넣기 칸 목록).
type WorkRow = (&'static str, usize, usize, usize);

/// 권한용 일 칸을 다루는 **자리** — 파일이 이미 목록에 있어도 자리가 하나 늘면 실패한다. 늘릴 때는 값이 `wake_origin` 의 함수(검증된
/// 임대·예약·카드·사람 글)에서 온 것인지 보고 수를 고친다. 옛 `work_id` 를 옮겨 담지 않는다.
#[test]
fn every_place_that_touches_the_work_column_is_counted() {
    const PLACES: &[WorkRow] = &[
        // 예약 넣기 문장에 칸을 더한다(+ 그 문장이 맞게 바뀌었는지 보는 단언).
        ("src/core/mcp/turn_wake.rs", 2, 0, 2),
        // 임대 넣기 문장에 칸을 더한다(+ 단언).
        ("src/core/turn_lease.rs", 2, 0, 2),
        // 예약 넣기 — 목적 다시 알림(끝난 턴의 일)·한도 대기(멈춘 턴의 일).
        ("src/core/objective_loop.rs", 1, 0, 1),
        ("src/core/quota_wait.rs", 2, 0, 1),
        // 시험 행에 연 턴의 일을 적고, 읽어서 결과 알림의 예약에 옮긴다.
        ("src/core/switch_trial.rs", 3, 0, 2),
        // 머지 판정의 그림자 — 임대의 일을 읽기만 한다.
        ("src/core/auth_work_shadow.rs", 2, 0, 0),
        // 도는 턴의 일에서 위쪽 스레드를 찾을 때 읽기만 한다(+ 권한 목록).
        ("src/core/thread_progress.rs", 3, 0, 0),
        // 일이 비었거나 담당이 다른 임대의 까닭 기록 — 읽기만 한다.
        ("src/core/lease_work_gap.rs", 13, 0, 0),
        // 카드에 적힌 일을 읽기만 한다 — 머지 권한 카드의 [이 일에 더하기].
        ("src/core/card_work.rs", 1, 0, 0),
        // 읽기만 한다 — 일이 안 적힌 머지 카드의 허락에서, 카드를 세운 턴부터 거슬러 올라가 원래 일을 찾는다.
        ("src/core/card_resume.rs", 8, 0, 0),
        // 읽기만 한다 — 이을 일이 없는 카드의 답에서 새 일을 세워도 되는지 본다. 세우는 문장은 `wake_origin.rs` 에 있다.
        ("src/core/card_root.rs", 6, 0, 0),
        // 카드에 적힌 일의 시킨 사람을 읽기만 한다 — 단계별로 누를 사람을 정하는 판정 · 권한 목록.
        ("src/core/decide_stage.rs", 2, 0, 0),
        // 임대의 일을 읽기만 한다 — 설정 변경이 지정한 사람의 요청에서 이어졌는지 판정할 때.
        ("src/core/setting_judge.rs", 1, 0, 0),
        // 끝난 임대의 일을 읽기만 한다 — 시킨 사람을 찾아 다른 사람의 글을 센다(+ 권한 목록).
        ("src/core/others_spoke.rs", 2, 0, 0),
        // 읽기만 한다 — 7일 허가를 시킨 사람별로 가를 때: 턴의 일을 시킨 사람, 일이 비었는지(도구만), 머지 허가와 1회 승인(임대 id 로), 권한 목록.
        ("src/core/grant_key.rs", 6, 0, 0),
        // 읽기만 한다 — 시킨 본인이 멈춘 뒤 예약·감시·깨움에 적힌 일이 그 사람이 시킨 것인지 견준다.
        ("src/core/requester_wakes.rs", 6, 0, 0),
        // 턴이 사람의 일에서 이어졌는지(채널 도구 허가를 실을지)와 일이 비었는지(「이번 턴만」 예외) 읽기만 한다.
        ("src/core/tool_work_judge.rs", 4, 0, 0),
        // 읽기만 한다 — 같은 감시의 앞 깨움을 닫을 때 같은 일의 것인지 견주기 하나, 감시를 시킨 사람 찾기 하나.
        ("src/core/pr_watch_status.rs", 2, 0, 0),
        // 같은 글의 깨움에 합칠 때(`MERGE_SQL`) + 권한 목록.
        ("src/core/wake_only.rs", 2, 1, 0),
        // 뿌리 일을 깨움에 적기(`OPEN_ROOTS_SQL`) 하나, 카드의 일(`NOTE_CARD_SQL`) 하나, 감시의 갈래(`ARM_WATCH_SQL`) 넣기·바꾸기, 한도 대기의 일 비우기
        // (`CLEAR_WAIT_SQL`) 하나. 감시로 깨우기 직전에 몫이 남았는지 보는 읽기(`WATCH_SHARE_SQL`) 넷. 나머지는 읽기(깨움에 적힌 일의 시킨 사람 견주기 둘을 넣어)·권한 목록.
        ("src/core/wake_origin.rs", 43, 3, 2),
        // 계획 단계 담당의 빈 턴을 채운다 — 임대(`FILL_LEASE_SQL`) 하나, 깨움(`FILL_WAKE_SQL`) 하나. 나머지는 읽기와 권한 목록.
        ("src/core/step_work.rs", 8, 2, 0),
        // 같이 넣기·단독 넣기, 사유 바꾸기.
        ("src/core/wake_write.rs", 3, 1, 2),
        // 임대의 일을 읽기만 한다 — 멈춘 턴의 부름을 거절할 때.
        ("src/core/turn_stopped.rs", 1, 0, 0),
        // push 기록 — 임대의 일을 읽기만 한다.
        ("src/core/work_push.rs", 1, 0, 0),
        // 시킨 일의 머지 — 임대의 일이 카드 답에서 이어졌는지 읽기만 한다.
        ("src/core/merge_asked_judge.rs", 1, 0, 0),
        // 명령 판정 기록 — 임대의 일이 비었는지와 그 뿌리가 글에서 섰는지 카드의 답에서 섰는지 읽기만 한다.
        ("src/core/command_look.rs", 2, 0, 0),
        // 읽기만 한다 — 턴에 지정한 연결을 이어 갈 한도 대기 줄을 고를 때 같은 일의 것을 먼저 본다.
        ("src/core/run_pick.rs", 2, 0, 0),
        // 읽기만 한다 — 기기 목록이 다른 부름이 걸려 있는 한도 대기 줄에 기댈 수 있는지, 같은 일의 것인지 견준다.
        ("src/core/device_pick.rs", 1, 0, 0),
        // 처음 부름의 깨움에 적힌 일을 기다림(`device_wait`)에 옮겨 적는다(넣기 하나). 나머지는 읽기.
        ("src/core/device_wait.rs", 3, 0, 1),
    ];
    let got: BTreeMap<String, (usize, usize, usize)> = src_flat()
        .into_iter()
        .filter_map(|(name, text)| {
            let n = text.matches("auth_work_id").count();
            let (set, listed) = work_writes(&text);
            (n > 0).then_some((name, (n, set, listed)))
        })
        .collect();
    let want: BTreeMap<String, (usize, usize, usize)> = PLACES
        .iter()
        .map(|(f, n, s, l)| ((*f).to_owned(), (*n, *s, *l)))
        .collect();
    assert_eq!(got, want);
    let golden = std::fs::read_to_string(root().join("golden/sql_fragments.json")).unwrap();
    assert!(!golden.contains("auth_work"));
    assert_eq!(
        in_migrations("add column", "auth_work_id"),
        set(&["280_wake_origin.sql", "283_auth_work_watch.sql"])
    );
}

/// 이미 선 임대의 일을 쓰는 문장은 하나뿐이고, 비어 있고 살아 있는 임대에만 쓴다. 부르는 곳은 위임이 커밋된 뒤 하나다.
#[test]
fn a_standing_lease_takes_a_work_in_one_place() {
    let src = src_flat();
    let writers: Vec<&str> = src
        .iter()
        .filter(|(_, t)| {
            t.match_indices("update secret_turn_lease").any(|(i, _)| {
                let rest = &t[i..];
                let set = &rest[..rest.find(" where ").unwrap_or(rest.len())];
                set.contains("auth_work_id")
            })
        })
        .map(|(n, _)| n.as_str())
        .collect();
    assert_eq!(writers, ["src/core/step_work.rs"]);
    assert!(src["src/core/step_work.rs"].contains(
        "set auth_work_id = $2::uuid where l.id = $1::uuid and l.auth_work_id is null and l.ended_at is null \
         and l.expires_at > now()"
    ));
    let calls: BTreeMap<String, usize> = src
        .iter()
        .map(|(n, t)| (n.clone(), t.matches("step_work::fill(").count()))
        .filter(|(_, c)| *c > 0)
        .collect();
    assert_eq!(calls, table(&[("src/core/msg_post.rs", 1)]));
    let post = &src["src/core/msg_post.rs"];
    assert!(post.find("tx.commit().await?; for t in told") < post.find("step_work::fill("));
}

/// 일 장부에 쓰는 문장은 `wake_origin.rs` 에만 있고, 지우는 문장은 없다. 시험용 도장은 `src` 에서 쓰지 않는다.
#[test]
fn only_wake_origin_writes_the_work_ledger() {
    const HOME: &str = "src/core/wake_origin.rs";
    // 사람 글의 뿌리·카드 답의 뿌리(`OPEN_CARD_ROOT_SQL`)·하위 일.
    assert_eq!(in_src("insert into", "auth_work"), table(&[(HOME, 3)]));
    assert_eq!(in_src("insert into", "auth_work_card"), table(&[(HOME, 1)]));
    // 고치기는 취소 적기 하나다(`CANCEL_WORK_SQL`) — 취소 칸 셋만 채우고, 적힌 취소는 바꾸거나 지우지 않는다.
    assert_eq!(in_src("update", "auth_work"), table(&[(HOME, 1)]));
    let cancel = harkroom_server::core::wake_origin::CANCEL_WORK_SQL;
    assert!(cancel.contains(
        "set canceled_at = now(), canceled_by_account_id = $2::uuid, canceled_via = $3::text "
    ));
    assert!(cancel.ends_with("k.canceled_at is null"));
    assert_eq!(in_src("update", "auth_work_card"), table(&[]));
    for verb in ["delete from", "merge into", "copy"] {
        for t in ["auth_work", "auth_work_card"] {
            assert_eq!(in_src(verb, t), table(&[]), "{verb} {t}");
        }
    }
    for (name, text) in src_flat() {
        assert!(
            !text.contains("stamp::for_test"),
            "{name}: Stamp::for_test is for tests only"
        );
    }
}

/// 뿌리 일은 글 쓰기·고치기 라우트가 인증한 사람 세션 글만 세운다 — 다른 길이 그 표지를 켜면 실패한다. 고치기는 새로 깬 에이전트만 본다.
#[test]
fn only_the_post_and_edit_routes_open_roots() {
    let src = src_flat();
    let places = |needle: &str| -> BTreeMap<String, usize> {
        src.iter()
            .filter_map(|(n, t)| {
                let c = t.matches(needle).count();
                (c > 0).then(|| (n.clone(), c))
            })
            .collect()
    };
    let post = "src/core/msg_post.rs";
    assert_eq!(places("open_roots(&mut"), table(&[(post, 1)]));
    assert_eq!(places("human_session: true"), table(&[]));
    // 라우트의 판정 한 번과 그 값을 싣는 자리 한 번.
    assert_eq!(
        src[post]
            .matches("let human_session = me.kind == human && auth.via == some(via::session)")
            .count(),
        1
    );
    assert_eq!(src[post].matches("human_session, ..origin").count(), 1);
    assert_eq!(places("human_session, ..origin"), table(&[(post, 1)]));
    let roots = harkroom_server::core::wake_origin::OPEN_ROOTS_SQL;
    assert!(roots.contains("w.origin in ('human_post', 'human_reply')"));
    assert!(!roots.contains("message_edit"));
    let edit = "src/core/msg_edit.rs";
    assert_eq!(places("open_edit_roots(&mut"), table(&[(edit, 1)]));
    for needle in [
        "let session = super::decide_routes::human_session(&me, &auth);",
        "if human_session { super::wake_origin::open_edit_roots(&mut tx, message, actor, &fresh).await; }",
    ] {
        assert_eq!(src[edit].matches(needle).count(), 1, "{needle}");
    }
    let roots = harkroom_server::core::wake_origin::OPEN_EDIT_ROOTS_SQL;
    assert!(roots.contains(
        "w.origin = 'message_edit' and w.account_id = any(string_to_array($3, ',')::uuid[])"
    ));
    assert!(!roots.contains("human_post"));
}

/// 카드의 답이 뿌리를 세우는 길은 카드를 세운 에이전트를 깨우는 자리 하나이고, 「원본에서 눌렀다」는 표지는 답하기 라우트의 로그인 세션만 얻는다.
#[test]
fn only_an_answer_on_the_original_opens_a_card_root() {
    let src = src_flat();
    let places = |needle: &str| -> BTreeMap<String, usize> {
        src.iter()
            .map(|(n, t)| (n.clone(), t.matches(needle).count()))
            .filter(|(_, c)| *c > 0)
            .collect()
    };
    let home = "src/core/wake_origin.rs";
    assert_eq!(places("card_root::opened("), table(&[(home, 1)]));
    // 이름을 정하는 자리, 라우트, 시험이 쓰는 길.
    assert_eq!(
        places("answeredon::original"),
        table(&[("src/core/ask.rs", 3)])
    );
    assert!(src["src/core/ask.rs"].contains(
        "let on = match super::decide_routes::human_session(&me, &auth) { true => answeredon::original, false => answeredon::token, };"
    ));
}

/// 위임 사슬의 일은 정해진 자리에서만 얻는다 — 하위 일은 의무를 세우는 곳 하나, 위임자의 일로 돌아가는 것은 결말·소식·재촉 하나씩.
/// 작업 판의 근삿값(`work.parent_id`·`wake.work_id`)과 위임의 부모 위임(`parent_delegation_id`)은 읽지 않는다.
#[test]
fn the_delegation_chain_has_one_place_each() {
    let src = src_flat();
    for (needle, file) in [
        ("wake_origin::delegated(", "src/core/delegate_write.rs"),
        ("wake_origin::delegation_done(", "src/core/turn_settle.rs"),
        (
            "wake_origin::delegation_news(",
            "src/loops/delegation_deadline.rs",
        ),
        (
            "wake_origin::delegation_notice(",
            "src/core/objective_stall.rs",
        ),
    ] {
        let got: BTreeMap<String, usize> = src
            .iter()
            .map(|(n, t)| (n.clone(), t.matches(needle).count()))
            .filter(|(_, c)| *c > 0)
            .collect();
        assert_eq!(got, table(&[(file, 1)]), "{needle}");
    }
    // 부모로 넘기는 값은 글을 쓴 턴의 도장에서만 온다.
    let post = &src["src/core/msg_post.rs"];
    assert_eq!(post.matches("let turn_work =").count(), 1);
    assert_eq!(
        post.matches("wakeorigin::agentcall => stamp.work(), _ => none")
            .count(),
        1
    );
    let home = &src["src/core/wake_origin.rs"];
    for old in [
        "w.work_id",
        "join work ",
        "from work ",
        "parent_delegation_id",
    ] {
        assert!(!home.contains(old), "{old}");
    }
}

/// 턴의 일을 다음 깨움에 넘기는 곳은 담당 견줌이 든 `handed_work` 만 부른다 — 견주지 않는 `turn_work` 는 `wake_origin.rs` 안에서만 쓴다.
#[test]
fn other_files_hand_on_only_the_assignees_work() {
    for (name, text) in src_flat() {
        assert!(!text.contains("wake_origin::turn_work("), "{name}");
    }
}

/// 자리 세는 눈 — 쓰기는 세고 별칭 붙은 읽기는 세지 않는다.
#[test]
fn the_work_scan_counts_writes() {
    for (s, want) in [
        ("update wake w set auth_work_id = $1", (1, 0)),
        ("update wake set reason = $2, auth_work_id=$1", (1, 0)),
        ("insert into wake (a, auth_work_id) values", (0, 1)),
        ("insert into wake (auth_work_id, a) values", (0, 1)),
        ("select w.auth_work_id, k.auth_work_id from wake w", (0, 0)),
    ] {
        assert_eq!(work_writes(s), want, "{s}");
    }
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

/// 취소는 세 자리에서만 적는다 — 사람의 멈춤 라우트, 일을 넘긴 에이전트의 `turn.cancel`, 멈춤 카드의 닫기.
#[test]
fn cancel_is_written_from_three_places() {
    let src = src_flat();
    for (needle, files) in [
        (
            "wake_origin::cancel_turn(",
            &[
                ("src/core/mcp/turn_cancel.rs", 1),
                ("src/core/relay_routes.rs", 1),
            ][..],
        ),
        (
            "wake_origin::cancel_goal(",
            &[("src/core/objective_stall.rs", 1)][..],
        ),
    ] {
        let got: BTreeMap<String, usize> = src
            .iter()
            .map(|(n, t)| (n.clone(), t.matches(needle).count()))
            .filter(|(_, c)| *c > 0)
            .collect();
        assert_eq!(got, table(files), "{needle}");
    }
}
