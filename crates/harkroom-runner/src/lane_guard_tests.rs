//! TS `packages/agent/test/laneWorkspaceGuard.test.ts` 의 사례를 그대로 옮겼다.
use super::*;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::sync::atomic::{AtomicU64, Ordering};

fn tmp(tag: &str) -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let p = std::env::temp_dir().join(format!(
        "hk-lane-guard-{tag}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    fs::canonicalize(&p).unwrap()
}

struct Dirs {
    ws: PathBuf,
    skills: PathBuf,
}

fn dirs() -> Dirs {
    let root = tmp("ws");
    let ws = root.join("ws");
    let skills = root.join("state").join("skills");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(skills.join("plain")).unwrap();
    Dirs { ws, skills }
}

fn write(p: &Path) {
    fs::write(p, "x").unwrap();
}

fn mkdirp(p: &Path) {
    fs::create_dir_all(p).unwrap();
}

#[test]
fn plain_files_only_is_empty() {
    let d = dirs();
    write(&d.ws.join("README.md"));
    mkdirp(&d.ws.join("src"));
    assert!(lane_workspace_violations(&d.ws, &d.skills).is_empty());
}

#[cfg(unix)]
#[test]
fn runner_skill_links_only_are_ours() {
    let d = dirs();
    for n in [".claude", ".agents"] {
        mkdirp(&d.ws.join(n).join("skills"));
        symlink(
            d.skills.join("plain"),
            d.ws.join(n).join("skills").join("plain"),
        )
        .unwrap();
    }
    assert!(lane_workspace_violations(&d.ws, &d.skills).is_empty());
}

#[test]
fn case_only_changes_are_caught() {
    let d = dirs();
    write(&d.ws.join("agents.md"));
    mkdirp(&d.ws.join(".Opencode").join("plugin"));
    write(&d.ws.join(".MCP.json"));
    write(&d.ws.join("Opencode.json"));
    assert_eq!(
        lane_workspace_violations(&d.ws, &d.skills),
        [".MCP.json", ".Opencode", "Opencode.json", "agents.md"]
    );
}

#[cfg(unix)]
#[test]
fn foreign_definitions_dirs_and_links_are_caught() {
    let a = dirs();
    mkdirp(&a.ws.join(".claude").join("skills").join("x"));
    assert_eq!(
        lane_workspace_violations(&a.ws, &a.skills),
        [".claude/skills/x"]
    );

    // 빈 `agents` 는 샌드박스 자리라 넘긴다(아래 `sandbox_empty_dirs_in_claude_are_ours`) — 정의 파일이 들면 걸린다.
    let b = dirs();
    mkdirp(&b.ws.join(".claude").join("agents"));
    write(&b.ws.join(".claude").join("agents").join("evil.md"));
    assert_eq!(
        lane_workspace_violations(&b.ws, &b.skills),
        [".claude/agents"]
    );

    let c = dirs();
    let elsewhere = tmp("other");
    mkdirp(&c.ws.join(".agents").join("skills"));
    symlink(
        &elsewhere,
        c.ws.join(".agents").join("skills").join("other"),
    )
    .unwrap();
    assert_eq!(
        lane_workspace_violations(&c.ws, &c.skills),
        [".agents/skills/other"]
    );
}

#[test]
fn other_instruction_names_are_caught() {
    let d = dirs();
    write(&d.ws.join("CLAUDE.local.md"));
    write(&d.ws.join("CONTEXT.md"));
    assert_eq!(
        lane_workspace_violations(&d.ws, &d.skills),
        ["CLAUDE.local.md", "CONTEXT.md"]
    );
}

// security F2: 링크 대상은 `sync_skills` 가 만드는 꼴과 정확히 같을 때만 우리 것이다.
#[cfg(unix)]
#[test]
fn sibling_prefix_and_dotdot_targets_are_caught() {
    let a = dirs();
    let sib = PathBuf::from(format!("{}-x/plain", a.skills.display()));
    mkdirp(&sib);
    mkdirp(&a.ws.join(".claude").join("skills"));
    symlink(&sib, a.ws.join(".claude").join("skills").join("plain")).unwrap();
    assert_eq!(
        lane_workspace_violations(&a.ws, &a.skills),
        [".claude/skills/plain"]
    );

    let b = dirs();
    mkdirp(&b.ws.join(".agents").join("skills"));
    symlink(
        format!("{}/../../ws", b.skills.display()),
        b.ws.join(".agents").join("skills").join("plain"),
    )
    .unwrap();
    assert_eq!(
        lane_workspace_violations(&b.ws, &b.skills),
        [".agents/skills/plain"]
    );
}

#[test]
fn unreadable_workspace_is_caught() {
    let d = dirs();
    assert_eq!(
        lane_workspace_violations(&d.ws.join("missing"), &d.skills),
        [UNREADABLE]
    );
}

#[test]
fn claude_md_verbatim_is_caught() {
    let d = dirs();
    write(&d.ws.join("CLAUDE.md"));
    assert_eq!(lane_workspace_violations(&d.ws, &d.skills), ["CLAUDE.md"]);
}

// security F1: codex 프로젝트 설정 폴더도 보호 이름이다.
#[test]
fn codex_dir_is_caught_whatever_it_holds() {
    let makers: [fn(&Path); 3] = [
        |ws| {
            mkdirp(&ws.join(".codex"));
            write(&ws.join(".codex").join("config.toml"));
        },
        |ws| mkdirp(&ws.join(".Codex")),
        |ws| mkdirp(&ws.join(".codex").join("skills")),
    ];
    for make in makers {
        let d = dirs();
        make(&d.ws);
        let got: Vec<String> = lane_workspace_violations(&d.ws, &d.skills)
            .iter()
            .map(|n| n.to_lowercase())
            .collect();
        assert_eq!(got, [".codex"]);
    }
}

#[test]
fn kilo_names_are_caught() {
    for (name, is_dir) in [
        ("kilo.json", false),
        ("kilo.jsonc", false),
        ("Kilo.JSON", false),
        (".kilo", true),
        (".kilocode", true),
        (".kilocoderules", false),
        (".KiloCodeRules", false),
    ] {
        let d = dirs();
        if is_dir {
            mkdirp(&d.ws.join(name));
        } else {
            write(&d.ws.join(name));
        }
        assert_eq!(lane_workspace_violations(&d.ws, &d.skills), [name]);
    }
}

#[test]
fn kilo_rules_dirs_are_caught() {
    for n in [".kilo", ".kilocode"] {
        let d = dirs();
        mkdirp(&d.ws.join(n).join("rules"));
        write(&d.ws.join(n).join("rules").join("x.md"));
        assert_eq!(lane_workspace_violations(&d.ws, &d.skills), [n]);
    }
}

#[cfg(unix)]
/// 러너 스킬 폴더 안 `skills/` 를 읽지 못하면 걸린 것으로 본다(TS 는 통과였다 — 머리말).
#[test]
fn unreadable_runner_skills_dir_is_caught() {
    use std::os::unix::fs::PermissionsExt;
    let d = dirs();
    let s = d.ws.join(".claude").join("skills");
    mkdirp(&s);
    fs::set_permissions(&s, fs::Permissions::from_mode(0o000)).unwrap();
    // root 로 돌면 0o000 도 읽힌다 — 그때는 이 사례가 성립하지 않아 넘어간다.
    let readable = fs::read_dir(&s).is_ok();
    let got = lane_workspace_violations(&d.ws, &d.skills);
    fs::set_permissions(&s, fs::Permissions::from_mode(0o755)).unwrap();
    if !readable {
        assert_eq!(got, [".claude/skills/(unreadable)"]);
    }
}

// security G3(2026-10-25): 하네스 판과 무관하게 부모 사슬도 본다 — 사람 홈 자리에서는 프로젝트 설정 파일 이름만.
struct Tree {
    home: PathBuf,
    ws: PathBuf,
}

fn tree() -> Tree {
    let home = tmp("parent");
    let ws = home
        .join(".harkroom-agent")
        .join("agent-1")
        .join("workspaces")
        .join("w");
    mkdirp(&ws);
    Tree { home, ws }
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

fn j(parts: &[&str]) -> String {
    parts
        .iter()
        .collect::<PathBuf>()
        .to_string_lossy()
        .into_owned()
}

#[test]
fn parent_chain_empty_ignores_global_home_dirs() {
    let t = tree();
    for d in [".claude", ".agents", ".codex", ".opencode"] {
        mkdirp(&t.home.join(d));
    }
    assert!(lane_parent_violations(&t.ws, &t.home).is_empty());
}

#[test]
fn parent_chain_catches_protected_and_home_project_files() {
    let t = tree();
    mkdirp(
        &t.home
            .join(".harkroom-agent")
            .join("agent-1")
            .join(".opencode"),
    );
    write(&t.home.join(".harkroom-agent").join("Kilo.JSON"));
    write(&t.home.join("opencode.json"));
    assert_eq!(
        lane_parent_violations(&t.ws, &t.home),
        sorted(vec![
            j(&[".harkroom-agent", "Kilo.JSON"]),
            j(&[".harkroom-agent", "agent-1", ".opencode"]),
            j(&["~", "opencode.json"]),
        ])
    );
}

#[test]
fn outside_home_is_skipped_and_unresolvable_is_caught() {
    let t = tree();
    let outside = tmp("outside");
    assert!(lane_parent_violations(&outside, &t.home).is_empty());
    assert_eq!(
        lane_parent_violations(&t.home.join("no-such").join("ws"), &t.home),
        [UNREADABLE]
    );
}

// security n1: 링크에서 멈추면 남은 부모를 안 보고 통과한다 — 하네스처럼 실제 경로 사슬을 본다.
#[cfg(unix)]
#[test]
fn linked_workspace_walks_real_parent_chain() {
    let t = tree();
    let real = t.home.join("real");
    mkdirp(&real.join("inner").join("ws"));
    write(&t.home.join("kilo.jsonc"));
    symlink(&real, t.home.join("link")).unwrap();
    assert_eq!(
        lane_parent_violations(&t.home.join("link").join("inner").join("ws"), &t.home),
        [j(&["~", "kilo.jsonc"])]
    );
}

// security F1: 홈의 하네스 설치 폴더는 설치 파일만 허용한다.
#[test]
fn home_install_dirs_allow_only_install_files() {
    let t = tree();
    for d in [".opencode", ".kilo"] {
        mkdirp(&t.home.join(d).join("bin"));
        mkdirp(&t.home.join(d).join("node_modules"));
    }
    for f in [
        "package.json",
        "package-lock.json",
        "bun.lock",
        ".gitignore",
    ] {
        write(&t.home.join(".opencode").join(f));
    }
    assert!(lane_parent_violations(&t.ws, &t.home).is_empty());
    write(&t.home.join(".opencode").join("opencode.json"));
    mkdirp(&t.home.join(".kilo").join("plugin"));
    write(&t.home.join(".kilo").join("plugin").join("x.js"));
    mkdirp(&t.home.join(".kilocode").join("rules"));
    assert_eq!(
        lane_parent_violations(&t.ws, &t.home),
        sorted(vec![
            j(&["~", ".opencode", "opencode.json"]),
            j(&["~", ".kilo", "plugin"]),
            j(&["~", ".kilocode", "rules"]),
        ])
    );
}

#[cfg(unix)]
/// claude 의 linux 키 격리(bwrap)가 남기는 빈 `.claude/agents`·`commands`·`hooks`·`.cc-writes` 는 넘긴다 — 스킬 링크와 같이 있어도, 홀로 있어도.
#[test]
fn sandbox_empty_dirs_in_claude_are_ours() {
    let d = dirs();
    let c = d.ws.join(".claude");
    mkdirp(&c.join("skills"));
    symlink(d.skills.join("plain"), c.join("skills").join("plain")).unwrap();
    for n in ["agents", "commands", "hooks", ".cc-writes"] {
        mkdirp(&c.join(n));
    }
    assert!(lane_workspace_violations(&d.ws, &d.skills).is_empty());

    let e = dirs();
    for n in ["agents", "commands", ".cc-writes"] {
        mkdirp(&e.ws.join(".claude").join(n));
    }
    assert!(lane_workspace_violations(&e.ws, &e.skills).is_empty());
}

#[cfg(unix)]
/// 그 폴더 안에 무엇이든 하나 있으면(파일·빈 하위 폴더), 링크이거나 파일이면 지금처럼 걸린다.
/// `.agents` 쪽은 넘기지 않는다(claude 샌드박스는 `.claude` 에만 만든다). 다른 이름(`rules` 등)도 걸린다.
#[test]
fn sandbox_dirs_with_content_or_links_are_caught() {
    for n in ["agents", "commands", "hooks", ".cc-writes"] {
        let a = dirs();
        mkdirp(&a.ws.join(".claude").join(n));
        write(&a.ws.join(".claude").join(n).join("x.md"));
        assert_eq!(
            lane_workspace_violations(&a.ws, &a.skills),
            [format!(".claude/{n}")],
            "{n} file"
        );

        let b = dirs();
        mkdirp(&b.ws.join(".claude").join(n).join("sub"));
        assert_eq!(
            lane_workspace_violations(&b.ws, &b.skills),
            [format!(".claude/{n}")],
            "{n} subdir"
        );

        let c = dirs();
        let empty = c.ws.parent().unwrap().join("empty");
        mkdirp(&empty);
        mkdirp(&c.ws.join(".claude"));
        symlink(&empty, c.ws.join(".claude").join(n)).unwrap();
        assert_eq!(
            lane_workspace_violations(&c.ws, &c.skills),
            [format!(".claude/{n}")],
            "{n} link"
        );

        let f = dirs();
        mkdirp(&f.ws.join(".claude"));
        write(&f.ws.join(".claude").join(n));
        assert_eq!(
            lane_workspace_violations(&f.ws, &f.skills),
            [format!(".claude/{n}")],
            "{n} as file"
        );

        let g = dirs();
        mkdirp(&g.ws.join(".agents").join(n));
        assert_eq!(
            lane_workspace_violations(&g.ws, &g.skills),
            [format!(".agents/{n}")],
            "{n} in .agents"
        );
    }
    let r = dirs();
    mkdirp(&r.ws.join(".claude").join("rules"));
    assert_eq!(
        lane_workspace_violations(&r.ws, &r.skills),
        [".claude/rules"]
    );
    // 대소문자만 바꾼 이름은 넘기지 않는다.
    let u = dirs();
    mkdirp(&u.ws.join(".claude").join("Agents"));
    assert_eq!(
        lane_workspace_violations(&u.ws, &u.skills),
        [".claude/Agents"]
    );
}

/// 로그에서 까닭을 바로 보도록 걸린 하위 이름만 싣는다 — 넘긴 빈 폴더·우리 스킬 링크는 섞지 않는다.
#[cfg(unix)]
#[test]
fn only_offending_sub_names_are_reported() {
    let d = dirs();
    let c = d.ws.join(".claude");
    mkdirp(&c.join("skills"));
    symlink(d.skills.join("plain"), c.join("skills").join("plain")).unwrap();
    mkdirp(&c.join(".cc-writes"));
    write(&c.join("settings.json"));
    mkdirp(&c.join("skills").join("evil"));
    assert_eq!(
        lane_workspace_violations(&d.ws, &d.skills),
        [".claude/settings.json", ".claude/skills/evil"]
    );

    // `.claude` 자신이 링크면 하위를 따라가지 않고 그 이름만 적는다.
    let l = dirs();
    let empty = l.ws.parent().unwrap().join("empty");
    mkdirp(&empty);
    symlink(&empty, l.ws.join(".claude")).unwrap();
    assert_eq!(lane_workspace_violations(&l.ws, &l.skills), [".claude"]);
}

/// 하위 이름은 턴이 지을 수 있다 — 줄바꿈으로 로그 줄을 꾸미거나 긴 이름·많은 이름으로 로그를 채우지 못한다.
#[cfg(unix)]
#[test]
fn reported_sub_names_are_escaped_and_bounded() {
    let d = dirs();
    let c = d.ws.join(".claude");
    mkdirp(&c);
    write(&c.join("a\n[mentionTurn] fake\u{1b}[31m"));
    write(&c.join("b".repeat(200)));
    for i in 0..5 {
        write(&c.join(format!("c{i}")));
    }
    let got = lane_workspace_violations(&d.ws, &d.skills);
    assert_eq!(got.len(), MAX_LOGGED_NAMES + 1, "{got:?}");
    assert!(got.contains(&".claude/(+2)".to_string()), "{got:?}");
    assert!(
        got.contains(&".claude/a\\n[mentionTurn] fake\\u{1b}[31m".to_string()),
        "{got:?}"
    );
    assert!(
        got.contains(&format!(".claude/{}…", "b".repeat(64))),
        "{got:?}"
    );
    assert!(got.iter().all(|n| !n.chars().any(char::is_control)));
}

/// 부모 사슬의 세 폴더(에이전트 상태 뿌리·에이전트 폴더·workspaces).
#[cfg(unix)]
fn parents(t: &Tree) -> [PathBuf; 3] {
    let root = t.home.join(".harkroom-agent");
    let agent = root.join("agent-1");
    let workspaces = agent.join("workspaces");
    [root, agent, workspaces]
}

#[cfg(unix)]
fn empty(p: &Path) {
    fs::write(p, "").unwrap();
}

/// 이 목록은 claude 2.1.358 을 linux 에서 돌려 뜬 것이다 — 상수를 그대로 돌려 쓰면 이름이 빠져도 초록이라 따로 적는다.
#[cfg(unix)]
const SEEN_IN_PARENT_CLAUDE: [&str; 12] = [
    "agents",
    "commands",
    "hooks",
    "launch.json",
    "loop.md",
    "output-styles",
    "routines",
    "scheduled_tasks.json",
    "settings.json",
    "settings.local.json",
    "skills",
    "workflows",
];

/// 다른 키 턴의 명령이 도는 동안(또는 claude 가 SIGKILL 로 죽은 뒤) 위 폴더에 있는 빈 자리는 넘긴다 — 명령 하나·겹친 명령 둘 다.
#[cfg(unix)]
#[test]
fn sandbox_placeholders_in_parents_are_passed() {
    let t = tree();
    for d in parents(&t) {
        mkdirp(&d.join(".claude"));
        empty(&d.join(".mcp.json"));
    }
    assert!(lane_parent_violations(&t.ws, &t.home).is_empty());
    for d in parents(&t) {
        for n in SEEN_IN_PARENT_CLAUDE {
            empty(&d.join(".claude").join(n));
        }
    }
    assert!(lane_parent_violations(&t.ws, &t.home).is_empty());
}

/// 내용·링크·모르는 이름·폴더·대소문자만 바꾼 이름이 하나라도 있으면 지금처럼 걸린다 — 어느 부모든.
#[cfg(unix)]
#[test]
fn anything_but_sandbox_placeholders_in_parents_is_caught() {
    type Make = fn(&Path);
    let cases: [(&str, &str, Make); 14] = [
        ("mcp content", ".mcp.json", |d| write(&d.join(".mcp.json"))),
        ("mcp dir", ".mcp.json", |d| mkdirp(&d.join(".mcp.json"))),
        ("mcp link to empty", ".mcp.json", |d| {
            empty(&d.join("target"));
            symlink(d.join("target"), d.join(".mcp.json")).unwrap();
        }),
        ("mcp dangling link", ".mcp.json", |d| {
            symlink(d.join("no-such"), d.join(".mcp.json")).unwrap();
        }),
        ("mcp hard link", ".mcp.json", |d| {
            empty(&d.join("target"));
            fs::hard_link(d.join("target"), d.join(".mcp.json")).unwrap();
        }),
        ("mcp case", ".MCP.json", |d| empty(&d.join(".MCP.json"))),
        ("claude file", ".claude", |d| empty(&d.join(".claude"))),
        ("claude link to empty dir", ".claude", |d| {
            mkdirp(&d.join("target"));
            symlink(d.join("target"), d.join(".claude")).unwrap();
        }),
        ("claude case", ".Claude", |d| mkdirp(&d.join(".Claude"))),
        ("settings content", ".claude", |d| {
            mkdirp(&d.join(".claude"));
            for n in SEEN_IN_PARENT_CLAUDE {
                empty(&d.join(".claude").join(n));
            }
            write(&d.join(".claude").join("settings.json"));
        }),
        ("settings link", ".claude", |d| {
            mkdirp(&d.join(".claude"));
            empty(&d.join("target"));
            symlink(d.join("target"), d.join(".claude").join("settings.json")).unwrap();
        }),
        ("unknown empty file", ".claude", |d| {
            mkdirp(&d.join(".claude"));
            empty(&d.join(".claude").join("CLAUDE.md"));
        }),
        ("dir inside", ".claude", |d| {
            mkdirp(&d.join(".claude").join("skills"));
        }),
        ("other protected name", "CLAUDE.md", |d| {
            empty(&d.join("CLAUDE.md"));
        }),
    ];
    for (what, name, make) in cases {
        for i in 0..3 {
            let t = tree();
            let d = parents(&t)[i].clone();
            make(&d);
            let want = d.strip_prefix(&t.home).unwrap().join(name);
            assert_eq!(
                lane_parent_violations(&t.ws, &t.home),
                [want.to_string_lossy().into_owned()],
                "{what} at {i}"
            );
        }
    }
}

/// 못 읽는 `.claude` 는 걸린다(fail-closed).
#[cfg(unix)]
#[test]
fn unreadable_parent_claude_is_caught() {
    use std::os::unix::fs::PermissionsExt;
    let t = tree();
    let c = t.home.join(".harkroom-agent").join(".claude");
    mkdirp(&c);
    fs::set_permissions(&c, fs::Permissions::from_mode(0o000)).unwrap();
    // root 로 돌면 0o000 도 읽힌다 — 그때는 이 사례가 성립하지 않아 넘어간다.
    let readable = fs::read_dir(&c).is_ok();
    let got = lane_parent_violations(&t.ws, &t.home);
    fs::set_permissions(&c, fs::Permissions::from_mode(0o755)).unwrap();
    if !readable {
        assert_eq!(got, [j(&[".harkroom-agent", ".claude"])]);
    }
}

/// 작업 폴더에서는 0바이트 `.mcp.json` 만 더 넘긴다 — 그 폴더의 `.claude` 에 든 0바이트 파일은 지금처럼 걸린다.
#[cfg(unix)]
#[test]
fn only_empty_mcp_json_is_passed_in_workspace() {
    let d = dirs();
    empty(&d.ws.join(".mcp.json"));
    for n in ["agents", "commands", ".cc-writes"] {
        mkdirp(&d.ws.join(".claude").join(n));
    }
    assert!(lane_workspace_violations(&d.ws, &d.skills).is_empty());

    write(&d.ws.join(".mcp.json"));
    assert_eq!(lane_workspace_violations(&d.ws, &d.skills), [".mcp.json"]);

    let l = dirs();
    let target = l.ws.parent().unwrap().join("target");
    empty(&target);
    symlink(&target, l.ws.join(".mcp.json")).unwrap();
    assert_eq!(lane_workspace_violations(&l.ws, &l.skills), [".mcp.json"]);

    let h = dirs();
    let target = h.ws.parent().unwrap().join("target");
    empty(&target);
    fs::hard_link(&target, h.ws.join(".mcp.json")).unwrap();
    assert_eq!(lane_workspace_violations(&h.ws, &h.skills), [".mcp.json"]);

    let s = dirs();
    mkdirp(&s.ws.join(".claude"));
    empty(&s.ws.join(".claude").join("settings.json"));
    empty(&s.ws.join("CLAUDE.md"));
    assert_eq!(
        lane_workspace_violations(&s.ws, &s.skills),
        [".claude/settings.json", "CLAUDE.md"]
    );
}

/// 목록을 읽은 뒤 사라진 이름은 없는 것이다 — 짧은 명령이 끝나는 순간과 겹쳐도 막지 않는다.
#[test]
fn placeholder_gone_after_listing_is_absent() {
    let d = tmp("gone");
    assert!(is_empty_file_or_gone(&d.join(".mcp.json")));
    assert!(is_sandbox_placeholder_in_parent(&d, ".claude"));
    assert!(!is_sandbox_placeholder_in_parent(&d, ".codex"));
}

// 작업 폴더·위 폴더·홈의 프로젝트 파일·홈의 설치 폴더가 모두 같은 꼴로 이름을 견준다.
#[test]
fn workspace_names_are_compared_in_one_form() {
    let d = dirs();
    write(&d.ws.join("agent\u{17f}.md"));
    assert_eq!(
        lane_workspace_violations(&d.ws, &d.skills),
        ["agent\u{17f}.md"]
    );
}

#[test]
fn parent_names_are_compared_in_one_form() {
    let p = tree();
    write(&p.home.join(".harkroom-agent").join("agent\u{17f}.md"));
    assert_eq!(
        lane_parent_violations(&p.ws, &p.home),
        [j(&[".harkroom-agent", "agent\u{17f}.md"])]
    );
}

#[test]
fn home_project_names_are_compared_in_one_form() {
    let h = tree();
    write(&h.home.join("opencode.j\u{17f}on"));
    assert_eq!(
        lane_parent_violations(&h.ws, &h.home),
        [j(&["~", "opencode.j\u{17f}on"])]
    );
}

#[test]
fn home_install_names_are_compared_in_one_form() {
    let i = tree();
    mkdirp(&i.home.join(".\u{212a}ilo").join("plugin"));
    assert_eq!(
        lane_parent_violations(&i.ws, &i.home),
        [j(&["~", ".\u{212a}ilo", "plugin"])]
    );
}
