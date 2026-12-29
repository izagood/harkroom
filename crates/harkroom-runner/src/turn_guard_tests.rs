use super::*;

#[test]
fn only_plain_front_matter_is_taken() {
    for ok in [
        "",
        "# 제목\nhooks: 본문",
        "---\nname: a\ndescription: hooks 를 다룬다\n---\nhooks: 본문",
        "\u{feff}---\r\nname: a\r\nallowed-tools:\r\n  - Read\r\n- Grep\r\n# 주석\r\n\r\n---\r\n",
        "---\nname: a\nmetadata:\n  hooks: 안쪽\n---\n",
        "---\n---\n",
    ] {
        assert!(plain(ok), "{ok:?}");
    }
    for no in [
        "---\nname: a\nhooks:\n  PreToolUse: []\n---\n",
        "\n\n---\nHooks: {}\n---\n",
        "---\nname: a\nmcpServers:\n  - x\n---\n",
        "---\n\"hooks\": {}\n---\n",
        "---\n'hooks': {}\n---\n",
        "---\n\"\\x68ooks\": {}\n---\n",
        "---\n? hooks\n: {}\n---\n",
        "---\n!!str hooks: {}\n---\n",
        "---\nhooks : {}\n---\n",
        "---\n{name: a, hooks: {}}\n---\n",
        "---\n  name: a\n  hooks: {}\n---\n",
        "---\nname: a\rhooks: {}\n---\n",
        "---\nname: a\u{2028}hooks: {}\n---\n",
        "---\nname: a\n--- \nhooks: {}\n---\n",
        "--- # x\nhooks: {}\n---\n",
        "---\nname: a\n",
    ] {
        assert!(!plain(no), "{no:?}");
    }
}

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

#[test]
fn the_names_seen_at_the_start_are_kept_only_when_every_definition_is_plain() {
    let dir = std::env::temp_dir().join(format!("hk-turn-guard-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (ws, config) = (dir.join("a/ws"), dir.join("config"));
    fs::create_dir_all(&ws).unwrap();
    let none = check(&ws, &config);
    assert!(none.agents && none.skills.is_empty());

    let ok = "---\nname: x\ndescription: y\n---\n";
    put(&ws.join(".claude/skills/one/SKILL.md"), ok);
    // 스킬에 딸린 문서는 정의가 아니다.
    let bad = "---\nname: x\nhooks: {}\n---\n";
    put(&ws.join(".claude/skills/one/a/b/c/d/e/f/g/h/note.md"), bad);
    put(&ws.join(".claude/skills/empty/readme.txt"), "글");
    put(&ws.join(".claude/commands/two.md"), "글");
    put(&ws.join("../.claude/skills/up/SKILL.md"), ok);
    put(&config.join("skills/mine/SKILL.md"), ok);
    put(&ws.join(".claude/agents/helper.md"), ok);
    let seen = check(&ws, &config);
    assert_eq!(seen.skills, ["mine", "one", "two", "up"]);
    assert!(seen.agents);

    for at in [
        ws.join(".claude/skills/one/SKILL.md"),
        ws.join(".claude/commands/deep/three.md"),
        ws.join(".claude/agents/helper.md"),
        ws.join("../.claude/agents/up.md"),
        config.join("agents/mine.md"),
    ] {
        let before = fs::read_to_string(&at).ok();
        put(&at, bad);
        assert_eq!(check(&ws, &config), Checked::default(), "{}", at.display());
        match before {
            Some(t) => fs::write(&at, t).unwrap(),
            None => fs::remove_file(&at).unwrap(),
        }
    }
    assert_eq!(check(&ws, &config), seen);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_skills_the_runner_installs_are_all_plain() {
    for s in crate::skills_sync::builtin_skills() {
        let body = crate::skills_sync::with_skill_header(&s.slug, &s.body);
        assert!(plain(&body), "{}", s.slug);
    }
}
