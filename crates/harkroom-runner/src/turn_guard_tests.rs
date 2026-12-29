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
    let none = check(&ws, &config).unwrap();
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
    let seen = check(&ws, &config).unwrap();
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
        assert_eq!(
            check(&ws, &config),
            Ok(Checked::default()),
            "{}",
            at.display()
        );
        match before {
            Some(t) => fs::write(&at, t).unwrap(),
            None => fs::remove_file(&at).unwrap(),
        }
    }
    assert_eq!(check(&ws, &config).unwrap(), seen);
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_turn_is_refused_when_a_skill_folder_is_also_a_plugin() {
    let dir = std::env::temp_dir().join(format!("hk-turn-guard-plugin-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (ws, config) = (dir.join("a/ws"), dir.join("config"));
    let ok = "---\nname: x\ndescription: y\n---\n";
    put(&ws.join(".claude/skills/one/SKILL.md"), ok);
    put(&ws.join(".claude/skills/readme.md"), "글");
    // 스킬 폴더의 바로 아래가 아니거나, 위 폴더의 것은 플러그인으로 읽히지 않는다.
    put(
        &ws.join(".claude/skills/one/sample/.claude-plugin/plugin.json"),
        "{}",
    );
    put(
        &ws.join("../.claude/skills/up/.claude-plugin/plugin.json"),
        "{}",
    );
    assert_eq!(check(&ws, &config).unwrap().skills, ["one"]);

    for skills in [ws.join(".claude/skills"), config.join("skills")] {
        for name in ["two", ".two"] {
            let at = skills.join(name);
            put(&at.join("SKILL.md"), ok);
            put(&at.join(".claude-plugin/plugin.json"), "{}");
            assert_eq!(check(&ws, &config), Err(Refused { at: at.clone() }));
            // 거절해도 폴더는 그대로 둔다.
            assert!(at.join(".claude-plugin/plugin.json").is_file());
            fs::remove_dir_all(&at).unwrap();
        }
    }
    assert!(check(&ws, &config).is_ok());

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let outside = dir.join("outside");
        put(&outside.join("p/.claude-plugin/plugin.json"), "{}");
        let link = ws.join(".claude/skills/link");
        symlink(outside.join("p"), &link).unwrap();
        assert_eq!(check(&ws, &config), Err(Refused { at: link.clone() }));
        fs::remove_file(&link).unwrap();
        // 끊긴 링크와 자기를 가리키는 링크.
        symlink(dir.join("gone"), &link).unwrap();
        assert!(check(&ws, &config).is_ok());
        fs::remove_file(&link).unwrap();
        symlink(&link, &link).unwrap();
        assert_eq!(check(&ws, &config), Err(Refused { at: link.clone() }));
        fs::remove_file(&link).unwrap();
        // 스킬 폴더 자체가 링크.
        fs::remove_dir_all(config.join("skills")).unwrap();
        symlink(&outside, config.join("skills")).unwrap();
        let at = config.join("skills/p");
        assert_eq!(check(&ws, &config), Err(Refused { at }));
    }
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn too_many_names_to_carry_block_them_all() {
    let dir = std::env::temp_dir().join(format!("hk-turn-guard-names-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let (ws, config) = (dir.join("ws"), dir.join("config"));
    let ok = "---\nname: x\n---\n";
    let add = |n: usize| put(&ws.join(format!(".claude/skills/{n:0>200}/SKILL.md")), ok);
    // 이름 하나가 203자(따옴표·쉼표 포함), base64 로 약 271바이트.
    (0..60).for_each(add);
    let seen = check(&ws, &config).unwrap();
    assert_eq!(seen.skills.len(), 60);
    assert!(encode_names(&seen.skills).len() <= NAMES_MAX);
    add(60);
    assert_eq!(check(&ws, &config), Ok(Checked::default()));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_skills_the_runner_installs_are_all_plain() {
    for s in crate::skills_sync::builtin_skills() {
        let body = crate::skills_sync::with_skill_header(&s.slug, &s.body);
        assert!(plain(&body), "{}", s.slug);
    }
}
